//! Command line flags.

use crate::demo::Start;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BenchKind {
    Idle,
}

#[derive(Clone, Debug, Default)]
pub struct Cli {
    /// Runs on synthetic data instead of a backend.
    pub demo: bool,
    /// What the demo starts with.
    pub start: Start,
    pub bench: Option<(BenchKind, u64)>,
    pub snapshot: Option<PathBuf>,
    /// Forces light or dark instead of following the OS (`Some(true)` is dark).
    pub dark: Option<bool>,
}

pub const USAGE: &str = "usage: zapfast-gpui-screens --demo [--start chats|login] [--bench idle --seconds N] [--snapshot DIR] [--appearance light|dark]";

impl Cli {
    pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Self, String> {
        let mut cli = Self::default();
        let mut bench = None;
        let mut seconds = None;
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            let mut value = |name: &str| args.next().ok_or_else(|| format!("{name} needs a value"));
            match arg.as_str() {
                "--demo" => cli.demo = true,
                "--start" => {
                    cli.start = match value("--start")?.as_str() {
                        "chats" => Start::Chats,
                        "login" => Start::Login,
                        other => return Err(format!("unknown start {other:?}")),
                    }
                }
                "--bench" => {
                    bench = Some(match value("--bench")?.as_str() {
                        "idle" => BenchKind::Idle,
                        other => return Err(format!("unknown bench {other:?}")),
                    })
                }
                "--seconds" => {
                    seconds = Some(
                        value("--seconds")?
                            .parse::<u64>()
                            .map_err(|_| "--seconds needs a number".to_owned())?,
                    )
                }
                "--snapshot" => cli.snapshot = Some(PathBuf::from(value("--snapshot")?)),
                "--appearance" => {
                    cli.dark = Some(match value("--appearance")?.as_str() {
                        "dark" => true,
                        "light" => false,
                        other => return Err(format!("unknown appearance {other:?}")),
                    })
                }
                other => return Err(format!("unknown flag {other:?}")),
            }
        }
        if let Some(kind) = bench {
            cli.bench = Some((kind, seconds.ok_or("--bench needs --seconds N")?));
        } else if seconds.is_some() {
            return Err("--seconds needs --bench".to_owned());
        }
        Ok(cli)
    }

    /// An automated run (a benchmark or snapshots): never takes focus.
    pub fn automated(&self) -> bool {
        self.bench.is_some() || self.snapshot.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Cli, String> {
        Cli::parse(args.iter().map(|a| (*a).to_owned()))
    }

    #[test]
    fn flags_are_read() {
        let cli = parse(&[
            "--demo",
            "--bench",
            "idle",
            "--seconds",
            "8",
            "--appearance",
            "dark",
        ])
        .unwrap();
        assert!(cli.demo && cli.automated());
        assert_eq!(cli.bench, Some((BenchKind::Idle, 8)));
        assert_eq!(cli.dark, Some(true));
        let cli = parse(&["--demo", "--start", "login", "--snapshot", "out"]).unwrap();
        assert_eq!(cli.start, Start::Login);
        assert_eq!(cli.snapshot, Some(PathBuf::from("out")));
        assert!(!parse(&["--demo"]).unwrap().automated());
    }

    #[test]
    fn mistakes_are_named() {
        assert!(
            parse(&["--bench", "idle"])
                .unwrap_err()
                .contains("--seconds")
        );
        assert!(parse(&["--seconds", "3"]).unwrap_err().contains("--bench"));
        assert!(parse(&["--nope"]).unwrap_err().contains("--nope"));
        assert!(parse(&["--start", "mars"]).is_err());
        assert!(parse(&["--snapshot"]).is_err());
    }
}
