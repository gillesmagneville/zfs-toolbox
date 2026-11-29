// SPDX-License-Identifier: GPL-3.0-only
//! Complete property lists, from `zfs get all` and `zpool get all`.

use crate::command::{Command, Tool};
use crate::runner::Runner;
use crate::{names, Error, Result};

/// Where the value of a property comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// Read-only or statistic (`-`).
    None,
    Default,
    Local,
    /// Inherited from the named dataset.
    Inherited(String),
    Received,
    Temporary,
    Other(String),
}

impl Source {
    pub fn parse(value: &str) -> Self {
        match value {
            "-" | "" => Source::None,
            "default" => Source::Default,
            "local" => Source::Local,
            "received" => Source::Received,
            "temporary" => Source::Temporary,
            other => match other.strip_prefix("inherited from ") {
                Some(from) => Source::Inherited(from.to_owned()),
                None => Source::Other(other.to_owned()),
            },
        }
    }

    /// Whether the value was set explicitly on this object.
    pub fn is_set_here(&self) -> bool {
        matches!(self, Source::Local | Source::Received)
    }
}

/// One property of a pool, dataset or snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Property {
    pub name: String,
    /// Exact value (`-p`: bytes and seconds as plain numbers).
    pub value: String,
    pub source: Source,
}

impl Property {
    /// User properties contain a colon (`com.example:backup`).
    pub fn is_user_property(&self) -> bool {
        self.name.contains(':')
    }
}

/// Parses `get -H -p -o property,value,source all` output.
pub fn parse_properties(program: &'static str, output: &str) -> Result<Vec<Property>> {
    output
        .lines()
        .filter(|l| !l.is_empty())
        .enumerate()
        .map(|(i, line)| {
            let mut fields = line.splitn(3, '\t');
            match (fields.next(), fields.next(), fields.next()) {
                (Some(name), Some(value), Some(source)) => Ok(Property {
                    name: name.to_owned(),
                    value: value.to_owned(),
                    source: Source::parse(source),
                }),
                _ => Err(Error::Parse {
                    program,
                    line: i + 1,
                    reason: "expected 3 columns".into(),
                }),
            }
        })
        .collect()
}

fn get_all(tool: Tool, target: &str) -> Command {
    Command {
        tool,
        args: [
            "get",
            "-H",
            "-p",
            "-o",
            "property,value,source",
            "all",
            target,
        ]
        .map(str::to_owned)
        .to_vec(),
    }
}

/// Every property of a dataset, volume or snapshot.
pub fn dataset_properties(runner: &dyn Runner, name: &str) -> Result<Vec<Property>> {
    if name.contains('@') {
        names::validate_snapshot_name(name)?;
    } else {
        names::validate_dataset_name(name)?;
    }
    parse_properties("zfs", &runner.run(&get_all(Tool::Zfs, name))?)
}

/// Every property of a pool.
pub fn pool_properties(runner: &dyn Runner, pool: &str) -> Result<Vec<Property>> {
    names::validate_pool_name(pool)?;
    parse_properties("zpool", &runner.run(&get_all(Tool::Zpool, pool))?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runner::FakeRunner;

    const SAMPLE: &str = "type\tfilesystem\t-
used\t20000000\t-
compression\tzstd\tinherited from rpool
recordsize\t1048576\tlocal
atime\toff\treceived
com.example:backup\tdaily\tlocal
mountpoint\t/home\tdefault
";

    #[test]
    fn parses_properties_and_sources() {
        let props = parse_properties("zfs", SAMPLE).unwrap();
        assert_eq!(props.len(), 7);
        assert_eq!(props[0].source, Source::None);
        assert_eq!(props[2].source, Source::Inherited("rpool".into()));
        assert!(props[3].source.is_set_here());
        assert_eq!(props[4].source, Source::Received);
        assert!(props[5].is_user_property());
        assert_eq!(props[6].source, Source::Default);
        assert!(parse_properties("zfs", "broken\n").is_err());
    }

    #[test]
    fn validates_before_running() {
        let runner = FakeRunner::with(&[(get_all(Tool::Zfs, "rpool/home"), SAMPLE)]);
        assert_eq!(dataset_properties(&runner, "rpool/home").unwrap().len(), 7);
        assert!(dataset_properties(&runner, "-o x").is_err());
        assert!(pool_properties(&runner, "rpool/home").is_err());
    }
}
