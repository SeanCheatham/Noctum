use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::config::Config;
use anyhow::Result;

#[derive(Clone)]
pub struct CommandLog {
    file: Arc<Mutex<File>>,
    pub path: PathBuf,
    started: Instant,
}

impl CommandLog {
    pub fn new(config: &Config) -> Result<Self> {
        let directory = config.data_dir().join("logs");
        fs::create_dir_all(&directory)?;
        let name = format!(
            "run-{}-{}.log",
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default(),
            std::process::id()
        );
        let path = directory.join(name);
        let file = OpenOptions::new()
            .create_new(true)
            .append(true)
            .open(&path)?;
        Ok(Self {
            file: Arc::new(Mutex::new(file)),
            path: path.canonicalize()?,
            started: Instant::now(),
        })
    }

    pub fn event(&self, message: &str) -> Result<()> {
        let line = format!("[{}s] {message}", self.started.elapsed().as_secs());
        eprintln!("{line}");
        writeln!(
            self.file
                .lock()
                .map_err(|_| anyhow::anyhow!("cannot open command log"))?,
            "{line}"
        )?;
        Ok(())
    }

    pub fn save(&self, message: &str) -> Result<()> {
        writeln!(
            self.file
                .lock()
                .map_err(|_| anyhow::anyhow!("cannot open command log"))?,
            "{message}"
        )?;
        Ok(())
    }
}

pub struct LogWriter(pub Option<CommandLog>);

impl Write for LogWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        io::stderr().write_all(bytes)?;
        if let Some(log) = &self.0 {
            log.file
                .lock()
                .map_err(|_| io::Error::other("cannot open command log"))?
                .write_all(bytes)?;
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        io::stderr().flush()
    }
}
