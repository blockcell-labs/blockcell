pub use blockcell_core::config::SandboxPolicy;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SandboxBackend {
    FullAccess,
    MacOsSeatbelt,
    LinuxBubblewrap,
    LinuxLandlockSeccomp,
    ApprovalRequired,
}

impl SandboxBackend {
    /// 该后端是否真正执行了给定的策略。
    pub fn enforces(self, policy: SandboxPolicy) -> bool {
        match self {
            Self::FullAccess => policy == SandboxPolicy::FullAccess,
            Self::MacOsSeatbelt | Self::LinuxBubblewrap | Self::LinuxLandlockSeccomp => true,
            Self::ApprovalRequired => false,
        }
    }
}
