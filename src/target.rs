//! The guest instruction set is fixed for each run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum GuestTarget {
    #[default]
    Aarch64,
}
impl GuestTarget {
    pub fn native() -> Self {
        Self::Aarch64
    }
    pub fn triple(self) -> &'static str {
        match self {
            Self::Aarch64 => "aarch64-unknown-linux-musl",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Aarch64 => "aarch64",
        }
    }
    pub fn binary(self) -> &'static str {
        match self {
            Self::Aarch64 => "qemu-system-aarch64",
        }
    }
    pub fn machine(self) -> &'static str {
        match self {
            Self::Aarch64 => "virt,gic-version=2",
        }
    }
    pub fn cpu(self) -> &'static str {
        match self {
            Self::Aarch64 => "cortex-a72",
        }
    }
    pub fn console(self) -> &'static str {
        match self {
            Self::Aarch64 => "console=ttyAMA0,115200 nokaslr random.trust_cpu=off random.trust_bootloader=on randomize_kstack_offset=off panic=1 loglevel=3",
        }
    }
}
