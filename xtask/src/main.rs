use std::env;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

const TARGET: &str = "riscv64imac-unknown-none-elf";

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask manifest must sit inside workspace root")
        .to_path_buf()
}

fn absolutize(cwd: &Path, p: &str) -> PathBuf {
    let path = PathBuf::from(p);
    let joined = if path.is_absolute() {
        path
    } else {
        cwd.join(path)
    };
    fs::canonicalize(&joined).unwrap_or(joined)
}

fn collect_boards(root: &Path) -> Result<Vec<String>, String> {
    let boards_dir = root.join("boards");
    let entries = fs::read_dir(&boards_dir)
        .map_err(|err| format!("failed to read '{}': {err}", boards_dir.display()))?;
    let mut boards = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|err| format!("failed reading directory entry: {err}"))?;
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) == Some("toml")
            && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
        {
            boards.push(stem.to_string());
        }
    }
    boards.sort();
    Ok(boards)
}

fn print_usage() {
    eprintln!(
        "\
Usage:
  cargo xtask boards
  cargo xtask build (--board <name> | --config <path>) [--fallback <path>] [--out <path>] [--debug]
  cargo xtask check"
    );
}

fn cmd_boards(root: &Path) -> Result<(), String> {
    for board in collect_boards(root)? {
        println!("{board}");
    }
    Ok(())
}

fn skip_ascii_ws(bytes: &[u8], mut i: usize) -> usize {
    while matches!(bytes.get(i), Some(b' ' | b'\t' | b'\r' | b'\n')) {
        i += 1;
    }
    i
}

fn parse_hex4(bytes: &[u8]) -> Result<u16, String> {
    let mut val = 0u16;
    for &b in bytes {
        let digit = match b {
            b'0'..=b'9' => b - b'0',
            b'a'..=b'f' => b - b'a' + 10,
            b'A'..=b'F' => b - b'A' + 10,
            _ => return Err(format!("invalid hex digit '{}' in \\u escape", b as char)),
        };
        val = (val << 4) | u16::from(digit);
    }
    Ok(val)
}

fn parse_json_string(s: &str, start: usize) -> Result<(String, usize), String> {
    let bytes = s.as_bytes();
    if bytes.get(start) != Some(&b'"') {
        return Err("expected JSON string".to_string());
    }
    let mut i = start + 1;
    let mut chunk_start = i;
    let mut out = String::new();

    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                out.push_str(&s[chunk_start..i]);
                return Ok((out, i + 1));
            }
            b'\\' => {
                out.push_str(&s[chunk_start..i]);
                i += 1;
                let esc = *bytes
                    .get(i)
                    .ok_or_else(|| "unterminated escape in JSON string".to_string())?;
                match esc {
                    b'"' | b'\\' | b'/' => {
                        out.push(esc as char);
                        i += 1;
                    }
                    b'b' => {
                        out.push('\x08');
                        i += 1;
                    }
                    b'f' => {
                        out.push('\x0c');
                        i += 1;
                    }
                    b'n' => {
                        out.push('\n');
                        i += 1;
                    }
                    b'r' => {
                        out.push('\r');
                        i += 1;
                    }
                    b't' => {
                        out.push('\t');
                        i += 1;
                    }
                    b'u' => {
                        let hex = bytes
                            .get(i + 1..i + 5)
                            .ok_or_else(|| "truncated \\u escape in JSON string".to_string())?;
                        let code = parse_hex4(hex)?;
                        i += 5;
                        let ch = if (0xD800..=0xDBFF).contains(&code) {
                            if bytes.get(i..i + 2) != Some(b"\\u") {
                                return Err(
                                    "missing low surrogate after high surrogate in JSON string"
                                        .to_string(),
                                );
                            }
                            let low_hex = bytes.get(i + 2..i + 6).ok_or_else(|| {
                                "truncated low surrogate escape in JSON string".to_string()
                            })?;
                            let low = parse_hex4(low_hex)?;
                            if !(0xDC00..=0xDFFF).contains(&low) {
                                return Err("invalid low surrogate in JSON string".to_string());
                            }
                            i += 6;
                            let cp = 0x10000
                                + ((u32::from(code - 0xD800) << 10) | u32::from(low - 0xDC00));
                            char::from_u32(cp).ok_or_else(|| {
                                "invalid Unicode scalar in JSON string".to_string()
                            })?
                        } else if (0xDC00..=0xDFFF).contains(&code) {
                            return Err("unpaired low surrogate in JSON string".to_string());
                        } else {
                            char::from_u32(u32::from(code)).ok_or_else(|| {
                                "invalid Unicode scalar in JSON string".to_string()
                            })?
                        };
                        out.push(ch);
                    }
                    _ => return Err(format!("unsupported JSON escape '\\{}'", esc as char)),
                }
                chunk_start = i;
            }
            _ => i += 1,
        }
    }

    Err("unterminated JSON string".to_string())
}

fn extract_top_level_json_string(json: &str, key: &str) -> Result<String, String> {
    let bytes = json.as_bytes();
    let mut i = 0usize;
    let mut depth = 0usize;

    while i < bytes.len() {
        match bytes[i] {
            b'{' | b'[' => {
                depth += 1;
                i += 1;
            }
            b'}' | b']' => {
                depth = depth
                    .checked_sub(1)
                    .ok_or_else(|| "unbalanced JSON delimiter".to_string())?;
                i += 1;
            }
            b'"' => {
                let (s, next_i) = parse_json_string(json, i)?;
                i = next_i;
                if depth == 1 {
                    let colon = skip_ascii_ws(bytes, i);
                    if bytes.get(colon) == Some(&b':') {
                        i = skip_ascii_ws(bytes, colon + 1);
                        if s == key {
                            let (val, _) = parse_json_string(json, i).map_err(|err| {
                                format!("invalid value for JSON key '{key}': {err}")
                            })?;
                            return Ok(val);
                        }
                    }
                }
            }
            _ => i += 1,
        }
    }

    Err(format!("missing top-level JSON key '{key}'"))
}

fn resolve_target_dir(root: &Path) -> Result<PathBuf, String> {
    let output = Command::new("cargo")
        .current_dir(root)
        .args(["metadata", "--no-deps", "--format-version", "1"])
        .output()
        .map_err(|err| format!("failed to run cargo metadata: {err}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "cargo metadata failed with {}: {}",
            output.status,
            stderr.trim()
        ));
    }
    let stdout = String::from_utf8(output.stdout)
        .map_err(|err| format!("cargo metadata output is not valid UTF-8: {err}"))?;
    let target_dir = extract_top_level_json_string(&stdout, "target_directory")?;
    if target_dir.is_empty() {
        return Err("cargo metadata returned an empty target_directory".to_string());
    }
    Ok(PathBuf::from(target_dir))
}

fn run_objcopy(elf: &Path, bin: &Path) -> Result<(), String> {
    for tool in ["llvm-objcopy", "rust-objcopy"] {
        match Command::new(tool)
            .args(["-O", "binary"])
            .arg(elf)
            .arg(bin)
            .status()
        {
            Ok(status) if status.success() => return Ok(()),
            Ok(status) => return Err(format!("{tool} exited with {status}")),
            Err(err) if err.kind() == ErrorKind::NotFound => continue,
            Err(err) => return Err(format!("failed to execute {tool}: {err}")),
        }
    }
    Err("neither llvm-objcopy nor rust-objcopy was found in PATH".to_string())
}

fn verify_entry_symbol(elf: &Path) -> Result<Option<String>, String> {
    let output = match Command::new("llvm-nm").arg("-n").arg(elf).output() {
        Ok(out) => out,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(format!("failed to execute llvm-nm: {err}")),
    };
    if !output.status.success() {
        return Err(format!("llvm-nm exited with {}", output.status));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut start_addr = None;
    let mut image_start_addr = None;
    for line in stdout.lines() {
        let mut parts = line.split_whitespace();
        let (Some(addr), Some(_ty), Some(sym)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        if sym == "_start" {
            start_addr = Some(addr.to_string());
        } else if sym == "__image_start" {
            image_start_addr = Some(addr.to_string());
        }
    }

    let start = start_addr.ok_or_else(|| "ELF missing _start symbol".to_string())?;
    let image_start =
        image_start_addr.ok_or_else(|| "ELF missing __image_start symbol".to_string())?;
    if start != image_start {
        return Err(format!(
            "_start (0x{start}) does not match __image_start (0x{image_start})"
        ));
    }
    Ok(Some(start))
}

fn take_arg(args: &mut impl Iterator<Item = String>, flag: &str) -> Result<String, String> {
    args.next()
        .ok_or_else(|| format!("missing value for {flag}"))
}

fn cmd_build(root: &Path, cwd: &Path, raw_args: Vec<String>) -> Result<(), String> {
    let mut board: Option<String> = None;
    let mut config: Option<PathBuf> = None;
    let mut fallback: Option<PathBuf> = None;
    let mut out: Option<PathBuf> = None;
    let mut release = true;

    let mut iter = raw_args.into_iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--board" => board = Some(take_arg(&mut iter, "--board")?),
            "--config" => config = Some(absolutize(cwd, &take_arg(&mut iter, "--config")?)),
            "--fallback" => fallback = Some(absolutize(cwd, &take_arg(&mut iter, "--fallback")?)),
            "--out" => {
                let raw_out = take_arg(&mut iter, "--out")?;
                let p = PathBuf::from(raw_out);
                out = Some(if p.is_absolute() { p } else { cwd.join(p) });
            }
            "--debug" => release = false,
            "-h" | "--help" => {
                print_usage();
                return Ok(());
            }
            other => return Err(format!("unknown option '{other}'")),
        }
    }

    let label = match (&board, &config) {
        (Some(_), Some(_)) => return Err("--board and --config are mutually exclusive".to_string()),
        (None, None) => {
            let boards = collect_boards(root)?;
            return Err(format!(
                "either --board or --config is required (available boards: {})",
                boards.join(", ")
            ));
        }
        (Some(name), None) => name.clone(),
        (None, Some(path)) => {
            if !path.is_file() {
                return Err(format!("config file '{}' does not exist", path.display()));
            }
            path.file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("custom")
                .to_string()
        }
    };

    if let Some(fb) = &fallback
        && !fb.is_file()
    {
        return Err(format!("fallback file '{}' does not exist", fb.display()));
    }

    let mut cmd = Command::new("cargo");
    cmd.current_dir(root)
        .args(["build", "--package", "sbi-reloader", "--target", TARGET])
        .env_remove("SBI_BOARD")
        .env_remove("SBI_BOARD_CONFIG")
        .env_remove("FALLBACK_SBI_PATH");
    if release {
        cmd.arg("--release");
    }
    if let Some(name) = &board {
        cmd.env("SBI_BOARD", name);
    }
    if let Some(cfg) = &config {
        cmd.env("SBI_BOARD_CONFIG", cfg);
    }
    if let Some(fb) = &fallback {
        cmd.env("FALLBACK_SBI_PATH", fb);
    }

    let status = cmd
        .status()
        .map_err(|err| format!("failed to run cargo build: {err}"))?;
    if !status.success() {
        return Err(format!("cargo build failed with {status}"));
    }

    let target_dir = resolve_target_dir(root)?;
    let profile = if release { "release" } else { "debug" };
    let elf = target_dir.join(TARGET).join(profile).join("sbi-reloader");
    let out_bin = out.unwrap_or_else(|| target_dir.join(format!("sbi-reloader-{label}.bin")));
    if let Some(parent) = out_bin.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|err| format!("failed to create '{}': {err}", parent.display()))?;
    }

    run_objcopy(&elf, &out_bin)?;
    let entry_addr = verify_entry_symbol(&elf)?;
    let size = fs::metadata(&out_bin)
        .map_err(|err| format!("failed to stat '{}': {err}", out_bin.display()))?
        .len();

    match entry_addr {
        Some(addr) => println!(
            "Built {} ({size} bytes, _start=0x{addr})",
            out_bin.display()
        ),
        None => println!("Built {} ({size} bytes)", out_bin.display()),
    }
    Ok(())
}

fn cmd_check(root: &Path) -> Result<(), String> {
    let status = Command::new("cargo")
        .current_dir(root)
        .args(["clippy", "--package", "xtask", "--", "-D", "warnings"])
        .status()
        .map_err(|err| format!("failed to run clippy for xtask: {err}"))?;
    if !status.success() {
        return Err(format!("clippy for xtask failed with {status}"));
    }

    for board in collect_boards(root)? {
        println!("Checking board '{board}'...");
        let status = Command::new("cargo")
            .current_dir(root)
            .args([
                "clippy",
                "--package",
                "sbi-reloader",
                "--target",
                TARGET,
                "--",
                "-D",
                "warnings",
            ])
            .env_remove("SBI_BOARD_CONFIG")
            .env_remove("FALLBACK_SBI_PATH")
            .env("SBI_BOARD", &board)
            .status()
            .map_err(|err| format!("failed to run clippy for board '{board}': {err}"))?;
        if !status.success() {
            return Err(format!("clippy for board '{board}' failed with {status}"));
        }
    }
    Ok(())
}

fn run() -> Result<(), String> {
    let root = workspace_root();
    let cwd = env::current_dir().map_err(|err| format!("failed to get cwd: {err}"))?;
    let mut args = env::args().skip(1);
    let Some(subcmd) = args.next() else {
        print_usage();
        return Err("missing subcommand".to_string());
    };

    match subcmd.as_str() {
        "boards" => cmd_boards(&root),
        "build" => cmd_build(&root, &cwd, args.collect()),
        "check" => cmd_check(&root),
        "-h" | "--help" => {
            print_usage();
            Ok(())
        }
        other => {
            print_usage();
            Err(format!("unknown subcommand '{other}'"))
        }
    }
}

fn main() -> ExitCode {
    if let Err(err) = run() {
        eprintln!("error: {err}");
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

#[cfg(test)]
mod tests {
    use super::extract_top_level_json_string;

    #[test]
    fn extracts_top_level_target_directory_ignoring_nested_keys() {
        let json = r#"{
            "packages": [{"metadata": {"target_directory": "/wrong/nested", "text": "a{b\"c"}}],
            "target_directory": "/tmp/custom-target",
            "version": 1
        }"#;
        let dir = extract_top_level_json_string(json, "target_directory").unwrap();
        assert_eq!(dir, "/tmp/custom-target");
    }

    #[test]
    fn handles_escaped_and_unicode_paths() {
        let json = r#"{"target_directory": "C:\\work\\中文\\\"quoted\"\\dir\/\u0041\uD83D\uDE00"}"#;
        let dir = extract_top_level_json_string(json, "target_directory").unwrap();
        assert_eq!(dir, "C:\\work\\中文\\\"quoted\"\\dir/A😀");
    }

    #[test]
    fn rejects_missing_top_level_key() {
        let json = r#"{"nested": {"target_directory": "/tmp/nested"}, "version": 1}"#;
        let err = extract_top_level_json_string(json, "target_directory").unwrap_err();
        assert!(err.contains("missing top-level JSON key 'target_directory'"));
    }
}
