//! Fedora executables must never be installed into the Windows client.
#[derive(Clone)]
pub struct Installation;

pub enum Outcome {
    Current,
    #[allow(dead_code)]
    Installed(u64),
}

pub fn version() -> String {
    let version = env!("CARGO_PKG_VERSION");
    match option_env!("TGRUST_SOURCE_REVISION") {
        Some(revision) if !revision.is_empty() => format!("{version} · Windows ({revision})"),
        _ => format!("{version} · Windows"),
    }
}

impl Installation {
    pub fn detect(_: bool) -> Result<Self, &'static str> {
        Err("Windows: обновление устанавливается заменой папки приложения после его закрытия.")
    }

    pub fn check(&self, _: impl Fn(u8)) -> anyhow::Result<Outcome> {
        Ok(Outcome::Current)
    }
}
