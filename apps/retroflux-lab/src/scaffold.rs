//! Generate a standalone emulator project from fixed, embedded files.
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;

use clap::{Arg, ArgMatches, Command};

use crate::AppResult;

macro_rules! templates {
    ($($path:literal),+ $(,)?) => {
        &[$(($path, include_str!(concat!("../../../templates/emulator/", $path)))),+]
    };
}

// Published revision shared by the SDK dependencies and the Lab launcher.
const RETROFLUX_REV: &str = "655818ac76ba708111c8a20aeb2397050bbb9985";

const FILES: &[(&str, &str)] = templates![
    ".github/workflows/ci.yml",
    ".gitignore",
    "AGENTS.md",
    "Cargo.toml.in",
    "NOTICE-Retroflux",
    "PLAN.md",
    "README.md",
    "ROADMAP.md",
    "clippy.toml",
    "deny.toml",
    "docs/quality.md",
    "examples/bench.rs",
    "examples/profile.json",
    "examples/profile.rs",
    "libretro/Cargo.toml.in",
    "libretro/core-info.toml",
    "libretro/src/lib.rs",
    "mise.toml",
    "retroflux.local.example.toml",
    "retroflux.toml",
    "src/lib.rs",
    "src/machine.rs",
    "src/profile.rs",
    "suites/gameplay/README.md",
    "tests/headless.rs",
    "tools/complexity/clippy.toml",
    "tools/lab.sh",
    "tools/pgo.sh",
];

pub(crate) fn command() -> Command {
    Command::new("new")
        .about("Create a standalone Rust emulator workspace without running any commands")
        .arg(
            Arg::new("name")
                .value_name("NAME")
                .required(true)
                .help("New directory and package name (lowercase slug)"),
        )
        .arg(
            Arg::new("system")
                .long("system")
                .value_name("SYSTEM")
                .help("System name (defaults to NAME)"),
        )
        .arg(
            Arg::new("reference")
                .long("reference")
                .value_name("NAME")
                .help("Reference identifier for the commented configuration example"),
        )
}

fn identifier<'a>(args: &'a ArgMatches, key: &str, default: &'a str) -> AppResult<&'a str> {
    let value = args.get_one::<String>(key).map_or(default, String::as_str);
    if !value.starts_with(|c: char| c.is_ascii_alphanumeric())
        || !value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
    {
        return Err(format!("--{key} must start with an ASCII letter or digit and use only ASCII letters, digits, '.', '_' or '-'").into());
    }
    Ok(value)
}

pub(crate) fn run(args: &ArgMatches) -> AppResult<()> {
    let name = args.get_one::<String>("name").expect("required by clap");
    if name.len() > 64
        || !name.starts_with(|c: char| c.is_ascii_lowercase())
        || name.split('-').any(|part| {
            part.is_empty()
                || !part
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        })
    {
        return Err("NAME must be a lowercase ASCII slug (up to 64 letters, digits and separating hyphens, starting with a letter)".into());
    }
    let ident = name.replace('-', "_");
    let system = args.get_one::<String>("system").unwrap_or(name);
    if system.len() + name.len() + " ()".len() > 512
        || system.ends_with(' ')
        || !system.starts_with(|c: char| c.is_ascii_alphanumeric())
        || !system
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b" ._-()".contains(&c))
    {
        return Err("--system expects a plain system name, e.g. 'Game Boy Color'".into());
    }
    let reference = identifier(args, "reference", "reference")?;
    let root = Path::new(name);
    create(root, FILES, |template| {
        template
            .replace("{{retroflux_rev}}", RETROFLUX_REV)
            .replace(
                "{{sdk_hooks}}",
                include_str!("../../../templates/sdk/published.rs.in").trim_end(),
            )
            .replace("{{name}}", name)
            .replace("{{crate}}", &ident)
            .replace("{{system}}", system)
            .replace("{{reference}}", reference)
    })?;
    println!("Created {name}. See {name}/README.md for setup and ROM-free checks.");
    Ok(())
}

fn create(root: &Path, files: &[(&str, &str)], render: impl Fn(&str) -> String) -> AppResult<()> {
    fs::create_dir(root).map_err(|error| format!("cannot create {}: {error}", root.display()))?;
    let dirs = [
        ".github",
        ".github/workflows",
        "docs",
        "examples",
        "libretro",
        "libretro/src",
        "src",
        "suites",
        "suites/gameplay",
        "suites/gameplay/acceptance",
        "suites/gameplay/compatibility",
        "suites/gameplay/diagnostics",
        "suites/gameplay/presets",
        "tests",
        "tools",
        "tools/complexity",
    ];
    let mut created = Vec::new();
    let result = (|| -> std::io::Result<()> {
        for dir in dirs {
            fs::create_dir(root.join(dir))?;
        }
        for &(path, template) in files {
            // Keep unrendered manifests invisible to Cargo's Git package discovery.
            let dest = root.join(path.strip_suffix(".in").unwrap_or(path));
            let mut file = File::create_new(&dest)?;
            created.push(dest);
            file.write_all(render(template).as_bytes())?;
        }
        Ok(())
    })();
    if let Err(error) = result {
        // Don't recursively delete anything another process may have added.
        for file in created {
            let _ = fs::remove_file(file);
        }
        for dir in dirs.into_iter().rev() {
            let _ = fs::remove_dir(root.join(dir));
        }
        if fs::remove_dir(root).is_err() {
            return Err(format!(
                "{error}; inspect partial project {} before retrying",
                root.display()
            )
            .into());
        }
        return Err(error.into());
    }
    Ok(())
}

#[test]
fn partial_creation_can_be_retried() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("port");
    let duplicate = [("src/lib.rs", "hello"), ("src/lib.rs", "world")];
    assert!(create(&root, &duplicate, str::to_owned).is_err());
    assert!(!root.exists());
    create(&root, &duplicate[..1], str::to_owned).unwrap();
}
