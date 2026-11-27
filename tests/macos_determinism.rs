#![cfg(target_os = "macos")]

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use noctum::ports::{MeasureRequest, Measurement, Measurer};
use noctum::runtime::{ContainerSession, Execution, RuntimeMeasurer};

fn fields(measurement: &Measurement) -> BTreeMap<String, String> {
    String::from_utf8(measurement.stdout.clone())
        .unwrap()
        .lines()
        .map(|line| {
            let (name, value) = line.split_once(' ').unwrap();
            (name.to_string(), value.to_string())
        })
        .collect()
}

#[tokio::test]
#[ignore = "requires the container worker; checks repeated cold boots under host load"]
async fn entropy_clocks_and_counters_repeat_across_cold_boots() {
    let data = PathBuf::from(std::env::var_os("NOCTUM_TEST_RUNTIME_DATA").unwrap())
        .canonicalize()
        .unwrap();
    eprintln!("Prepare the patched measurement kernel and worker.");
    noctum::runtime::prepare_image(&data).await.unwrap();
    std::fs::create_dir_all(data.join("worktrees")).unwrap();
    let directory = tempfile::tempdir_in(data.join("worktrees")).unwrap();
    let root = directory.path();
    std::fs::write(
        root.join("probe.c"),
        include_bytes!("../qemu/fixtures/determinism.c"),
    )
    .unwrap();
    std::fs::write(root.join(".gitignore"), "/result-*/\n/probe\n").unwrap();
    let initialized =
        noctum::process::run(root, "git", &["init", "-q"], &[], Duration::from_secs(15)).await;
    assert!(initialized.success, "{}", initialized.combined());
    let session = ContainerSession::start(&data, &[]).await.unwrap();
    let execution = Execution::Container(session.clone());
    let result = async {
        let mut baseline = None;
        let mut executable_size = 0;
        for variant in 0..2 {
            let mut args = vec![
                "-static", "-pthread", "-O2", "-Wall", "-Wextra", "-Werror", "probe.c", "-o",
                "probe",
            ];
            if variant == 1 {
                args.push("-DPROBE_PADDING=1");
            }
            let built = execution
                .run(root, "musl-gcc", &args, &[], Duration::from_secs(60))
                .await;
            anyhow::ensure!(built.success, "{}", built.combined());
            let size = std::fs::metadata(root.join("probe"))?.len();
            anyhow::ensure!(
                variant == 0 || size >= executable_size + 131072,
                "the second executable must contain the added data"
            );
            executable_size = size;
            let measurer = RuntimeMeasurer::Container(session.clone());
            let mut first: Option<Measurement> = None;
            for sample in 0..4 {
                eprintln!("Cold boot: executable {variant}, sample {sample}.");
                std::fs::write(
                    root.join(".DS_Store"),
                    format!("Finder sample {variant}/{sample}"),
                )?;
                let mut load = if sample >= 2 {
                    Some(
                        tokio::process::Command::new("sh")
                            .args(["-c", "while :; do :; done"])
                            .kill_on_drop(true)
                            .spawn()?,
                    )
                } else {
                    None
                };
                let measured = measurer
                    .measure(&MeasureRequest {
                        worktree: root.into(),
                        working_directory: None,
                        harness: root.join("probe"),
                        guest_exe: "/work/probe".into(),
                        args: vec!["10000".into()],
                        timeout_secs: 120,
                        scratch: root.join(format!("result-{variant}-{sample}")),
                        memory_mb: 512,
                    })
                    .await;
                if let Some(child) = load.as_mut() {
                    child.kill().await?;
                    child.wait().await?;
                }
                let measured = measured?;
                anyhow::ensure!(
                    measured.exit_code == 0 && measured.dump.error.is_none(),
                    "{measured:?}"
                );
                let observed = fields(&measured);
                anyhow::ensure!(observed.len() == 10, "missing observations: {observed:?}");
                let frequency: u64 = observed["counter"]
                    .split_whitespace()
                    .next()
                    .unwrap()
                    .parse()?;
                anyhow::ensure!(frequency > 0, "counter frequency must be positive");
                for name in ["startup", "getrandom", "urandom", "boot_id"] {
                    anyhow::ensure!(
                        observed[name].bytes().any(|byte| byte != b'0'),
                        "{name} must not be a zero stream"
                    );
                }
                if let Some(first) = &first {
                    anyhow::ensure!(
                        measured.matches(first),
                        "cold boot observations differed: first={:?}, next={:?}",
                        fields(first),
                        observed
                    );
                    let instructions =
                        |m: &Measurement| m.dump.blocks.iter().copied().collect::<BTreeMap<_, _>>();
                    anyhow::ensure!(
                        instructions(&measured) == instructions(first),
                        "instruction records differed across cold boots"
                    );
                } else {
                    first = Some(measured);
                }
            }
            let observed = fields(first.as_ref().unwrap());
            println!(
                "Variant {variant}: {} instructions; {observed:?}",
                first.as_ref().unwrap().total
            );
            if let Some(previous) = &baseline {
                let previous: &BTreeMap<String, String> = previous;
                for name in ["startup", "getrandom", "urandom", "boot_id"] {
                    anyhow::ensure!(
                        previous[name] == observed[name],
                        "{name} changed with the executable size"
                    );
                }
            } else {
                baseline = Some(observed);
            }
        }
        Ok::<_, anyhow::Error>(())
    }
    .await;
    let stopped = session.stop().await;
    result.and(stopped).unwrap();
}
