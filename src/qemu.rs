//! Pinned QEMU guests with one vCPU and a fixed CPU model.
//! Current bundles boot from a RAM archive with fixed clocks and seed.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};

use crate::ports::{MeasureRequest, Measurement, Measurer};
use crate::process::signal_group;
use crate::profile::{self, ProfileDump};
use crate::target::GuestTarget;

mod ram;
pub const MEASUREMENT_VERSION: &str = "ram-insn-v4";

pub struct QemuRunner {
    bundle: PathBuf,
    target: GuestTarget,
}

impl QemuRunner {
    pub fn at_bundle(bundle: PathBuf) -> Self {
        Self {
            bundle,
            target: GuestTarget::native(),
        }
    }

    async fn measure_ram(&self, req: &MeasureRequest, bundle: &Path) -> Result<Measurement> {
        std::fs::create_dir_all(&req.scratch)?;
        let input = ram::build(bundle, req).await?;
        let input_hash = crate::hashutil::sha256_file(&input)?;
        let args = ram_args(bundle, self.target, req.memory_mb, &input, &req.scratch);
        let started = Instant::now();
        let mut child = spawn_qemu(bundle, &args, &req.scratch, self.target)?;
        let pid = child.id().unwrap_or(0);
        let result =
            tokio::time::timeout(Duration::from_secs(req.timeout_secs), child.wait()).await;
        match result {
            Ok(Ok(status)) if status.success() => {}
            _ => {
                signal_group(pid, "-KILL");
                let _ = child.kill().await;
                bail!(
                    "guest failed or timed out after {} seconds\n{}",
                    req.timeout_secs,
                    qemu_logs(&req.scratch)
                );
            }
        }
        let serial = std::fs::read(req.scratch.join("serial.log"))?;
        ram::unpack(&serial, &req.scratch).with_context(|| qemu_logs(&req.scratch))?;
        let log = crate::hashutil::tail_str(&String::from_utf8_lossy(&serial), crate::LOG_LIMIT);
        let mut measurement = read_measurement(
            &req.scratch,
            &req.scratch.join("dump.txt"),
            started.elapsed(),
            &log,
        )?;
        measurement.load_bias =
            profile::elf_load_bias(&std::fs::read(&req.harness)?, measurement.load_bias)?;
        std::fs::write(req.scratch.join("input.sha256"), &input_hash)?;
        measurement.serial_log = format!("Guest input: {input_hash}\n{}", measurement.serial_log);
        Ok(measurement)
    }
}

impl Measurer for QemuRunner {
    async fn measure(&self, req: &MeasureRequest) -> Result<Measurement> {
        ensure_tools(&self.bundle, self.target)?;
        let version = std::fs::read_to_string(self.bundle.join("MEASUREMENT_VERSION"))
            .context("measurement version is missing; run noctum runtime prepare")?;
        if version.trim() != MEASUREMENT_VERSION {
            bail!(
                "unsupported measurement version {}; run noctum runtime prepare",
                version.trim()
            );
        }
        self.measure_ram(req, &self.bundle).await
    }
}

fn ram_args(
    bundle: &Path,
    target: GuestTarget,
    memory_mb: u32,
    input: &Path,
    scratch: &Path,
) -> Vec<String> {
    vec![
        "-accel".into(),
        "tcg".into(),
        "-machine".into(),
        target.machine().into(),
        "-cpu".into(),
        target.cpu().into(),
        "-smp".into(),
        "1".into(),
        "-m".into(),
        memory_mb.to_string(),
        "-display".into(),
        "none".into(),
        "-L".into(),
        bundle.join("pc-bios").display().to_string(),
        "-nic".into(),
        "none".into(),
        "-seed".into(),
        "1".into(),
        "-rtc".into(),
        "base=2000-01-01T00:00:00,clock=vm".into(),
        "-icount".into(),
        "shift=0,sleep=off".into(),
        "-no-reboot".into(),
        "-kernel".into(),
        bundle.join("vmlinuz").display().to_string(),
        "-initrd".into(),
        input.display().to_string(),
        "-append".into(),
        target.console().into(),
        "-chardev".into(),
        format!(
            "file,id=ser,path={}",
            qemu_option(&scratch.join("serial.log"))
        ),
        "-serial".into(),
        "chardev:ser".into(),
        "-plugin".into(),
        format!(
            "{},output={}",
            qemu_option(&bundle.join("noctum_profile.so")),
            qemu_option(&scratch.join("dump.txt"))
        ),
    ]
}

fn qemu_option(path: &Path) -> String {
    path.to_string_lossy().replace(',', ",,")
}

fn ensure_tools(bundle: &Path, target: GuestTarget) -> Result<()> {
    for name in [
        target.binary(),
        "qemu-img",
        "noctum_profile.so",
        "vmlinuz",
        "kernel.config",
        "kernel.patch",
        "initramfs.cpio.gz",
    ] {
        if !bundle.join(name).is_file() {
            bail!("QEMU bundle is missing {name} in {}", bundle.display());
        }
    }
    if !bundle.join("pc-bios").join("bios-256k.bin").is_file() {
        bail!(
            "QEMU bundle is missing pc-bios/bios-256k.bin in {}",
            bundle.display()
        );
    }
    Ok(())
}

fn spawn_qemu(
    bundle: &Path,
    args: &[String],
    log_dir: &Path,
    target: GuestTarget,
) -> Result<tokio::process::Child> {
    let stdout = std::fs::File::create(log_dir.join("qemu.stdout"))?;
    let stderr = std::fs::File::create(log_dir.join("qemu.stderr"))?;
    let mut command = tokio::process::Command::new(bundle.join(target.binary()));
    command
        .args(args)
        .current_dir(bundle)
        .stdin(std::process::Stdio::null())
        .stdout(stdout)
        .stderr(stderr)
        .kill_on_drop(true);
    #[cfg(unix)]
    {
        command.process_group(0);
    }
    command.spawn().context("start the ARM64 measurement guest")
}

fn read_measurement(
    scratch: &Path,
    dump_path: &Path,
    elapsed: Duration,
    serial_log: &str,
) -> Result<Measurement> {
    let dump_text = std::fs::read_to_string(dump_path).unwrap_or_default();
    let dump = if dump_text.is_empty() {
        ProfileDump {
            total: 0,
            blocks: Vec::new(),
            error: Some("missing profile dump".into()),
        }
    } else {
        profile::parse_dump(&dump_text)?
    };
    let stdout = std::fs::read(scratch.join("stdout")).unwrap_or_default();
    let stderr = std::fs::read(scratch.join("stderr")).unwrap_or_default();
    let exit_code = std::fs::read_to_string(scratch.join("exit"))
        .ok()
        .and_then(|text| text.trim().parse().ok())
        .unwrap_or(128);
    let (load_bias, map_start, map_end) =
        parse_map(&std::fs::read_to_string(scratch.join("map")).unwrap_or_default());
    Ok(Measurement {
        memory: None,
        total: dump.total,
        stdout,
        stderr,
        exit_code,
        wall_ms: elapsed.as_millis() as u64,
        dump,
        map_start,
        map_end,
        load_bias,
        serial_log: serial_log.to_string(),
    })
}

fn parse_map(text: &str) -> (u64, u64, u64) {
    let mut bias = 0;
    let mut start = 0;
    let mut end = 0;
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        match parts.next() {
            Some("bias") => bias = parse_hex(parts.next().unwrap_or("0")),
            Some("start") => start = parse_hex(parts.next().unwrap_or("0")),
            Some("end") => end = parse_hex(parts.next().unwrap_or("0")),
            _ => {}
        }
    }
    (bias, start, end)
}

fn parse_hex(text: &str) -> u64 {
    let text = text.strip_prefix("0x").unwrap_or(text);
    u64::from_str_radix(text, 16).unwrap_or(0)
}

fn qemu_logs(dir: &Path) -> String {
    let mut out = String::new();
    for name in ["serial.log", "qemu.stderr", "qemu.stdout"] {
        let text = std::fs::read_to_string(dir.join(name)).unwrap_or_default();
        if text.is_empty() {
            continue;
        }
        out.push_str(name);
        out.push('\n');
        out.push_str(&crate::hashutil::tail_str(&text, 4096));
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ram_guest_has_no_host_input_devices_or_clock() {
        {
            let target = GuestTarget::Aarch64;
            let args = ram_args(
                Path::new("/bundle"),
                target,
                512,
                Path::new("/input.cpio.gz"),
                Path::new("/scratch"),
            );
            let text = args.join(" ");
            assert!(text.contains("-seed 1"));
            assert!(text.contains("clock=vm"));
            assert!(text.contains("shift=0,sleep=off"));
            assert!(text.contains("random.trust_cpu=off"));
            assert!(text.contains("random.trust_bootloader=on"));
            assert!(text.contains("-initrd /input.cpio.gz"));
            assert!(!args
                .iter()
                .any(|a| ["-fsdev", "-drive", "-qmp", "-loadvm"].contains(&a.as_str())));
        }
    }

    #[test]
    fn map_line_is_the_load_bias() {
        let (bias, start, end) = parse_map("bias 0x400000\nstart 0x401000\nend 0x402000\n");
        assert_eq!(bias, 0x400000);
        assert_eq!(start, 0x401000);
        assert_eq!(end, 0x402000);
    }

    #[tokio::test]
    async fn unsupported_bundle_versions_are_rejected_before_guest_start() {
        let directory = tempfile::tempdir().unwrap();
        for name in [
            GuestTarget::Aarch64.binary(),
            "qemu-img",
            "noctum_profile.so",
            "vmlinuz",
            "kernel.config",
            "kernel.patch",
            "initramfs.cpio.gz",
            "pc-bios/bios-256k.bin",
        ] {
            let file = directory.path().join(name);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, []).unwrap();
        }
        let request = MeasureRequest {
            worktree: directory.path().into(),
            working_directory: None,
            harness: directory.path().join("missing"),
            guest_exe: "/work/missing".into(),
            args: Vec::new(),
            timeout_secs: 1,
            scratch: directory.path().join("scratch"),
            memory_mb: 512,
        };
        let runner = QemuRunner::at_bundle(directory.path().into());
        assert!(runner
            .measure(&request)
            .await
            .unwrap_err()
            .to_string()
            .contains("measurement version is missing"));
        std::fs::write(directory.path().join("MEASUREMENT_VERSION"), "unsupported").unwrap();
        assert!(runner
            .measure(&request)
            .await
            .unwrap_err()
            .to_string()
            .contains("unsupported measurement version"));
        assert!(!request.scratch.exists());
    }
}
