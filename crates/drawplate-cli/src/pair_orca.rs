#![forbid(unsafe_code)]

//! Cross-platform 1-command Snapmaker Orca pairing (`drawplate pair-orca`).
//!
//! Installs two empirically verified U1 process presets (`Drawplate Safe 0.6mm U1.json` and
//! `Drawplate Safe 0.4mm U1.json`) pre-wired with `elefant_foot_compensation = 0`,
//! `brim_object_gap = 0.06`, `wall_generator = arachne`, Textured PEI Layer-1 squish, and
//! `post_process` pointing at Drawplate's verification hook script.
//!
//! Tracks installed hashes in `.drawplate-pair.json` so `--status` reports `installed | missing |
//! modified` and `--unpair` removes only unmodified Drawplate-owned presets.

use crate::parse_flags;
use drawplate_u1_core::sha256::sha256_hex;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const MANIFEST_NAME: &str = ".drawplate-pair.json";
const PRESET_06_FILE: &str = "Drawplate Safe 0.6mm U1.json";
const PRESET_04_FILE: &str = "Drawplate Safe 0.4mm U1.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PairManifest {
    schema: String,
    hook_path: String,
    files: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PresetPairStatus {
    pub nozzle_mm: f64,
    pub filename: String,
    pub state: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairOrcaReport {
    pub ok: bool,
    pub action: String,
    pub profile_dir: Option<String>,
    pub hook_path: Option<String>,
    /// The presets are installed and the hook can be started.
    pub paired: bool,
    pub hook_ready: bool,
    #[serde(default)]
    pub hook_executable: bool,
    /// The program the hook would run, found the way the hook finds it.
    #[serde(default)]
    pub verifier_path: Option<String>,
    #[serde(default)]
    pub verifier_ready: bool,
    /// The user folder Orca says it is using. `None` when its settings do not say.
    #[serde(default)]
    pub active_account: Option<String>,
    /// `paired`, a verifier that starts, and presets in the account Orca is using.
    #[serde(default)]
    pub paired_ready: bool,
    pub presets: Vec<PresetPairStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

fn default_orca_profile_root() -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| {
            PathBuf::from(h)
                .join("Library")
                .join("Application Support")
                .join("Snapmaker_Orca")
        })
    } else if cfg!(target_os = "windows") {
        std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("Snapmaker_Orca"))
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .map(|c| c.join("Snapmaker_Orca"))
    }
}

fn configured_account(root: &Path) -> Option<String> {
    let raw = fs::read_to_string(root.join("Snapmaker_Orca.conf")).ok()?;
    let conf: serde_json::Value = serde_json::from_str(&raw[..=raw.rfind('}')?]).ok()?;
    match conf["app"]["preset_folder"].as_str().map(str::trim) {
        None | Some("") => root
            .join("user")
            .join("default")
            .is_dir()
            .then(|| "default".to_owned()),
        Some(folder)
            if folder == "."
                || folder == ".."
                || folder.contains('/')
                || folder.contains('\\')
                || folder.contains(':')
                || folder.bytes().any(|b| b < 0x20) =>
        {
            None
        }
        Some(folder) => Some(folder.to_owned()),
    }
}

fn resolve_process_dir_in(root: &Path) -> Result<PathBuf, String> {
    let user_dir = root.join("user");
    // Orca makes the folder of an account it uses, so one that is missing is an old name.
    if let Some(folder) = configured_account(root).map(|account| user_dir.join(account))
        && folder.is_dir()
    {
        return Ok(folder.join("process"));
    }
    let default_proc = user_dir.join("default").join("process");
    if default_proc.is_dir() {
        return Ok(default_proc);
    }
    if user_dir.is_dir() {
        let mut candidates = Vec::new();
        if let Ok(entries) = fs::read_dir(&user_dir) {
            for entry in entries.flatten() {
                let p = entry.path().join("process");
                if p.is_dir() {
                    candidates.push(p);
                }
            }
        }
        if candidates.len() == 1 {
            return Ok(candidates.remove(0));
        }
        if candidates.len() > 1 {
            return Err(
                "Multiple Snapmaker Orca user profiles found; pass --profile-dir <absolute-path>."
                    .to_owned(),
            );
        }
    }
    Ok(default_proc)
}

fn resolve_process_dir(explicit: Option<&str>) -> Result<PathBuf, String> {
    if let Some(raw) = explicit {
        let p = PathBuf::from(raw);
        if !p.is_absolute() {
            return Err("--profile-dir must be an absolute path.".to_owned());
        }
        return Ok(p);
    }
    let root = default_orca_profile_root()
        .ok_or_else(|| "Could not determine user home directory for Snapmaker Orca.".to_owned())?;
    resolve_process_dir_in(&root)
}

/// A regular file, also behind a symlink, that the system can start.
fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    let executable = {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    };
    #[cfg(not(unix))]
    let executable = path.extension().is_some_and(|ext| {
        ["cmd", "bat", "exe"]
            .iter()
            .any(|known| ext.eq_ignore_ascii_case(known))
    });
    meta.is_file() && executable
}

/// Finds the verifier in the same order as `scripts/orca-postprocess.sh` and `.cmd`.
fn resolve_verifier(
    hook: &Path,
    configured: Option<&OsStr>,
    search_path: Option<&OsStr>,
) -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "drawplate.exe"
    } else {
        "drawplate"
    };
    let on_path = |name: &OsStr| {
        search_path
            .into_iter()
            .flat_map(std::env::split_paths)
            .map(|dir| dir.join(name))
            .find(|file| is_executable_file(file))
    };
    if let Some(configured) = configured.filter(|c| !c.is_empty()) {
        let direct = Path::new(configured);
        let found = if direct.components().count() > 1 {
            is_executable_file(direct).then(|| direct.to_path_buf())
        } else {
            on_path(configured)
        };
        if found.is_some() {
            return found;
        }
    }
    let dir = hook.parent()?;
    let beside = |relative: &str| {
        Some(dir.join(relative).join(name)).filter(|file| is_executable_file(file))
    };
    beside("..")
        .or_else(|| beside(""))
        .or_else(|| on_path(OsStr::new(name)))
        .or_else(|| beside("../target/release"))
        .or_else(|| beside("../target/debug"))
}

/// Orca keeps the active user folder in `Snapmaker_Orca.conf`, JSON followed by a checksum line.
fn active_account(process_dir: &Path) -> Option<String> {
    let root = process_dir.ancestors().nth(3)?;
    configured_account(root)
}

/// Orca hands `post_process` to a shell, so a path with spaces needs quotes and control characters
/// are refused on every platform.
fn hook_command(hook_path: &str) -> Result<String, String> {
    if let Some(bad) = hook_path.chars().find(|c| c.is_control()) {
        return Err(format!(
            "The hook path {hook_path:?} contains control character {bad:?}, which cannot be placed safely in a slicer post_process setting."
        ));
    }
    if cfg!(windows) {
        windows_hook_command(hook_path)
    } else if is_plain_path(hook_path) {
        Ok(hook_path.to_owned())
    } else {
        Ok(format!("'{}'", hook_path.replace('\'', r"'\''")))
    }
}

/// `cmd` fills in `%NAME%` even between quotes and has no safe way to write a quote or a line break,
/// so a path that holds one of these is refused.
fn windows_hook_command(hook_path: &str) -> Result<String, String> {
    if let Some(bad) = hook_path
        .chars()
        .find(|c| matches!(c, '"' | '%' | '\n' | '\r'))
    {
        return Err(format!(
            "The hook path {hook_path:?} contains {bad:?}, which the Windows command line would not read as part of the path. Move Drawplate to a folder without it."
        ));
    }
    Ok(if is_plain_path(hook_path) {
        hook_path.to_owned()
    } else {
        format!("\"{hook_path}\"")
    })
}

fn is_plain_path(path: &str) -> bool {
    path.chars()
        .all(|c| c.is_alphanumeric() || "/\\:._-".contains(c))
}

/// Writes next to the target and renames, so that a reader sees the old file or the new one, never
/// half of one.
fn write_whole(target: &Path, bytes: &[u8]) -> Result<(), String> {
    let name = target
        .file_name()
        .ok_or_else(|| format!("{} is not a file name.", target.display()))?
        .to_string_lossy();
    let tmp = target.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    fs::write(&tmp, bytes)
        .and_then(|()| fs::rename(&tmp, target))
        .map_err(|e| {
            let _ = fs::remove_file(&tmp);
            format!("Failed writing {}: {e}", target.display())
        })
}

fn resolve_hook_path(explicit: Option<&str>) -> Option<PathBuf> {
    if let Some(raw) = explicit {
        // Orca runs the hook from its own folder.
        return Some(std::path::absolute(raw).unwrap_or_else(|_| PathBuf::from(raw)));
    }
    let script_name = if cfg!(target_os = "windows") {
        "orca-postprocess.cmd"
    } else {
        "orca-postprocess.sh"
    };
    if let Ok(cwd) = std::env::current_dir() {
        let cand = cwd.join("scripts").join(script_name);
        if cand.is_file() {
            return Some(cand);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        for ancestor in exe.ancestors().skip(1).take(4) {
            let cand = ancestor.join("scripts").join(script_name);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

fn render_preset_json(nozzle_mm: f64, hook_command: &str) -> String {
    let (name, inherits, printer, l1_width, l1_height) = if nozzle_mm >= 0.55 {
        (
            "Drawplate Safe 0.6mm U1",
            "0.24mm Standard @Snapmaker U1 (0.6 nozzle)",
            "Snapmaker U1 (0.6 nozzle)",
            "0.72",
            "0.28",
        )
    } else {
        (
            "Drawplate Safe 0.4mm U1",
            "0.20mm Standard @Snapmaker U1 (0.4 nozzle)",
            "Snapmaker U1 (0.4 nozzle)",
            "0.50",
            "0.20",
        )
    };
    let val = json!({
        "name": name,
        "type": "process",
        "from": "User",
        "version": "2.4.3.0",
        "inherits": inherits,
        "compatible_printers": [printer],
        "elefant_foot_compensation": "0",
        "brim_type": "outer_only",
        "brim_width": "4",
        "brim_object_gap": "0.06",
        "initial_layer_line_width": l1_width,
        "initial_layer_print_height": l1_height,
        "initial_layer_speed": "20",
        "wall_generator": "arachne",
        "post_process": [hook_command]
    });
    serde_json::to_string_pretty(&val).unwrap_or_else(|_| "{}".to_owned()) + "\n"
}

fn read_manifest(process_dir: &Path) -> Option<PairManifest> {
    let raw = fs::read_to_string(process_dir.join(MANIFEST_NAME)).ok()?;
    serde_json::from_str(&raw).ok()
}

fn inspect_preset_state(
    process_dir: &Path,
    filename: &str,
    manifest: Option<&PairManifest>,
) -> String {
    let path = process_dir.join(filename);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == ErrorKind::NotFound => return "missing".to_owned(),
        Err(_) => return "unreadable".to_owned(),
    };
    let actual_sha = format!("sha256:{}", sha256_hex(&[&bytes]));
    if let Some(m) = manifest
        && let Some(expected_sha) = m.files.get(filename)
    {
        if expected_sha == &actual_sha {
            return "installed".to_owned();
        }
        return "modified".to_owned();
    }
    "conflict".to_owned()
}

/// The part of the report that says whether a slice in Orca would really be checked.
fn readiness_report(
    action: &str,
    process_dir: &Path,
    hook_path: Option<String>,
    presets: Vec<PresetPairStatus>,
) -> PairOrcaReport {
    let hook = hook_path.as_deref().map(Path::new);
    let hook_ready = hook.is_some_and(is_executable_file);
    let verifier = hook.and_then(|hook| {
        resolve_verifier(
            hook,
            std::env::var_os("DRAWPLATE_BIN").as_deref(),
            std::env::var_os("PATH").as_deref(),
        )
    });
    let account = active_account(process_dir);
    let folder = process_dir.parent().and_then(Path::file_name);
    let account_in_use = account
        .as_deref()
        .is_none_or(|name| folder == Some(OsStr::new(name)));
    let paired = presets.iter().all(|p| p.state == "installed") && hook_ready;
    PairOrcaReport {
        ok: true,
        action: action.to_owned(),
        profile_dir: Some(process_dir.to_string_lossy().to_string()),
        paired,
        hook_ready,
        hook_executable: hook_ready,
        paired_ready: paired && verifier.is_some() && account_in_use,
        verifier_ready: verifier.is_some(),
        verifier_path: verifier.map(|p| p.to_string_lossy().to_string()),
        active_account: account,
        hook_path,
        presets,
        error: None,
    }
}

pub fn pair_orca_in_dir(process_dir: &Path, hook_path: &Path) -> Result<PairOrcaReport, String> {
    if !is_executable_file(hook_path) {
        return Err(format!(
            "{} is not an executable file, so Orca could not run it.",
            hook_path.display()
        ));
    }
    // A path that cannot be handed over is refused before anything is written.
    let hook_str = hook_path.to_string_lossy().to_string();
    let command = hook_command(&hook_str)?;
    fs::create_dir_all(process_dir)
        .map_err(|e| format!("Failed to create {}: {e}", process_dir.display()))?;
    let existing = read_manifest(process_dir);
    let mut files_map = existing
        .as_ref()
        .map(|m| m.files.clone())
        .unwrap_or_default();
    let mut statuses = Vec::new();

    for (nozzle_mm, filename) in [(0.6, PRESET_06_FILE), (0.4, PRESET_04_FILE)] {
        let cur_state = inspect_preset_state(process_dir, filename, existing.as_ref());
        if cur_state != "missing" && cur_state != "installed" {
            statuses.push(PresetPairStatus {
                nozzle_mm,
                filename: filename.to_owned(),
                state: cur_state,
            });
            continue;
        }
        let body = render_preset_json(nozzle_mm, &command);
        let digest = format!("sha256:{}", sha256_hex(&[body.as_bytes()]));
        write_whole(&process_dir.join(filename), body.as_bytes())?;
        files_map.insert(filename.to_owned(), digest);
        statuses.push(PresetPairStatus {
            nozzle_mm,
            filename: filename.to_owned(),
            state: "installed".to_owned(),
        });
    }

    let manifest = PairManifest {
        schema: "drawplate.orca-pair/v1".to_owned(),
        hook_path: hook_str.clone(),
        files: files_map,
    };
    let manifest_bytes = serde_json::to_vec_pretty(&manifest)
        .map_err(|e| format!("Failed serializing pair manifest: {e}"))?;
    write_whole(&process_dir.join(MANIFEST_NAME), &manifest_bytes)?;

    Ok(readiness_report(
        "pair",
        process_dir,
        Some(hook_str),
        statuses,
    ))
}

pub fn status_orca_in_dir(process_dir: &Path, fallback_hook: Option<&Path>) -> PairOrcaReport {
    let manifest = read_manifest(process_dir);
    let hook_str = manifest
        .as_ref()
        .map(|m| m.hook_path.clone())
        .or_else(|| fallback_hook.map(|p| p.to_string_lossy().to_string()));
    let presets: Vec<PresetPairStatus> = [(0.6, PRESET_06_FILE), (0.4, PRESET_04_FILE)]
        .into_iter()
        .map(|(nozzle_mm, filename)| PresetPairStatus {
            nozzle_mm,
            filename: filename.to_owned(),
            state: inspect_preset_state(process_dir, filename, manifest.as_ref()),
        })
        .collect();
    readiness_report("status", process_dir, hook_str, presets)
}

/// Deletes a file and looks again, because only a missing file is an unpaired file.
fn remove_and_confirm(path: &Path) -> Result<(), String> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != ErrorKind::NotFound => {
            return Err(format!("Could not remove {}: {e}", path.display()));
        }
        _ => {}
    }
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        _ => Err(format!("{} is still there after removal.", path.display())),
    }
}

pub fn unpair_orca_in_dir(process_dir: &Path) -> Result<PairOrcaReport, String> {
    let manifest = read_manifest(process_dir);
    let mut presets = Vec::new();
    let mut any_kept = false;

    for (nozzle_mm, filename) in [(0.6, PRESET_06_FILE), (0.4, PRESET_04_FILE)] {
        let state = inspect_preset_state(process_dir, filename, manifest.as_ref());
        if state == "unreadable" {
            return Err(format!(
                "Could not read {}, so it was not removed.",
                process_dir.join(filename).display()
            ));
        }
        if state == "installed" {
            remove_and_confirm(&process_dir.join(filename))?;
            presets.push(PresetPairStatus {
                nozzle_mm,
                filename: filename.to_owned(),
                state: "missing".to_owned(),
            });
        } else {
            if state == "modified" || state == "conflict" {
                any_kept = true;
            }
            presets.push(PresetPairStatus {
                nozzle_mm,
                filename: filename.to_owned(),
                state,
            });
        }
    }

    if !any_kept {
        remove_and_confirm(&process_dir.join(MANIFEST_NAME))?;
    }

    Ok(PairOrcaReport {
        ok: true,
        action: "unpair".to_owned(),
        profile_dir: Some(process_dir.to_string_lossy().to_string()),
        hook_path: manifest.map(|m| m.hook_path),
        active_account: active_account(process_dir),
        presets,
        ..Default::default()
    })
}

pub fn cmd_pair_orca(args: &[String]) -> ExitCode {
    let (_pos, vals, bools) = match parse_flags(
        args,
        &["--profile-dir", "--hook"],
        &["--status", "--unpair", "--json"],
    ) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    let json_mode = bools.contains("--json");
    let status_only = bools.contains("--status");
    let unpair = bools.contains("--unpair");

    let process_dir = match resolve_process_dir(vals.get("--profile-dir").copied()) {
        Ok(d) => d,
        Err(e) => {
            if json_mode {
                let err_rep = PairOrcaReport {
                    action: "error".to_owned(),
                    error: Some(e),
                    ..Default::default()
                };
                println!("{}", serde_json::to_string_pretty(&err_rep).unwrap());
            } else {
                eprintln!("{e}");
            }
            return ExitCode::from(2);
        }
    };

    let hook = resolve_hook_path(vals.get("--hook").copied());
    let result = if status_only {
        Ok(status_orca_in_dir(&process_dir, hook.as_deref()))
    } else if unpair {
        unpair_orca_in_dir(&process_dir)
    } else {
        match hook {
            Some(ref h) => pair_orca_in_dir(&process_dir, h),
            None => Err(
                "Could not locate Drawplate post-processing hook script; pass --hook <path>."
                    .to_owned(),
            ),
        }
    };

    match result {
        Ok(rep) => {
            if json_mode {
                println!("{}", serde_json::to_string_pretty(&rep).unwrap());
            } else {
                println!(
                    "Drawplate Orca Pair ({}): paired={} profile={}",
                    rep.action,
                    rep.paired,
                    rep.profile_dir.as_deref().unwrap_or("unknown")
                );
                for p in &rep.presets {
                    println!("  - {:.1} mm: {} ({})", p.nozzle_mm, p.filename, p.state);
                }
                if !unpair {
                    println!(
                        "  Ready: {} (hook executable: {}, verifier: {}, Orca account: {})",
                        rep.paired_ready,
                        rep.hook_executable,
                        rep.verifier_path.as_deref().unwrap_or("not found"),
                        rep.active_account.as_deref().unwrap_or("unknown")
                    );
                }
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            if json_mode {
                let err_rep = PairOrcaReport {
                    action: "error".to_owned(),
                    profile_dir: Some(process_dir.to_string_lossy().to_string()),
                    hook_path: hook.map(|h| h.to_string_lossy().to_string()),
                    error: Some(e),
                    ..Default::default()
                };
                println!("{}", serde_json::to_string_pretty(&err_rep).unwrap());
            } else {
                eprintln!("pair-orca failed: {e}");
            }
            ExitCode::from(3)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "drawplate-pair-orca-test-{label}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A file the system can start, named the way each platform needs it.
    fn program(dir: &Path, stem: &str) -> PathBuf {
        let path = dir.join(if cfg!(windows) {
            format!("{stem}.exe")
        } else {
            stem.to_owned()
        });
        fs::create_dir_all(dir).unwrap();
        fs::write(&path, "#!/bin/sh\nexit 0\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        path
    }

    /// P1-09: the verifier is found next to the hook, without help from PATH.
    #[test]
    fn verifier_is_resolved_in_the_order_the_hook_uses() {
        let dir = temp_dir("vérifier ü");
        let hook = program(&dir.join("scripts"), "hook");
        assert_eq!(resolve_verifier(&hook, None, None), None);
        let same = |found: Option<PathBuf>, expected: &Path| {
            assert_eq!(
                fs::canonicalize(found.unwrap()).unwrap(),
                fs::canonicalize(expected).unwrap()
            );
        };
        let debug = program(&dir.join("target/debug"), "drawplate");
        same(resolve_verifier(&hook, None, None), &debug);
        let release = program(&dir.join("target/release"), "drawplate");
        same(resolve_verifier(&hook, None, None), &release);
        let bin = program(&dir.join("bin"), "drawplate");
        let path = bin.parent().unwrap().as_os_str();
        same(resolve_verifier(&hook, None, Some(path)), &bin);
        let beside = program(&dir.join("scripts"), "drawplate");
        same(resolve_verifier(&hook, None, Some(path)), &beside);
        let above = program(&dir, "drawplate");
        same(resolve_verifier(&hook, None, Some(path)), &above);
        same(resolve_verifier(&hook, Some(bin.as_os_str()), None), &bin);
        // A stale DRAWPLATE_BIN falls through, as it does in the hook.
        same(
            resolve_verifier(&hook, Some(dir.join("gone").as_os_str()), None),
            &above,
        );
        let _ = fs::remove_dir_all(&dir);
    }

    /// P0-07: only a hook that starts, a verifier that starts and the active account are ready.
    #[test]
    fn paired_ready_needs_hook_verifier_and_active_account() {
        let dir = temp_dir("ready");
        let hook = program(&dir.join("scripts"), "hook");
        let proc_dir = dir.join("user/default/process");
        assert!(
            pair_orca_in_dir(&proc_dir, &dir).is_err(),
            "a folder is not a hook"
        );
        assert!(!proc_dir.exists());

        program(&dir, "drawplate");
        let ready = pair_orca_in_dir(&proc_dir, &hook).unwrap();
        assert!(
            ready.paired && ready.hook_executable && ready.verifier_ready && ready.paired_ready
        );
        assert_eq!(ready.active_account, None);
        let json = serde_json::to_value(&ready).unwrap();
        for key in [
            "verifierReady",
            "verifierPath",
            "hookExecutable",
            "activeAccount",
            "pairedReady",
        ] {
            assert!(json.get(key).is_some(), "{key}");
        }

        let conf = |folder: &str| {
            let body =
                format!("{{\"app\":{{\"preset_folder\":\"{folder}\"}}}}\n# MD5 checksum 00\n");
            fs::write(dir.join("Snapmaker_Orca.conf"), body).unwrap();
            status_orca_in_dir(&proc_dir, None)
        };
        let signed_in = conf("12345");
        assert_eq!(signed_in.active_account.as_deref(), Some("12345"));
        assert!(signed_in.paired && !signed_in.paired_ready);
        let local = conf("");
        assert_eq!(local.active_account.as_deref(), Some("default"));
        assert!(local.paired_ready);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&hook, fs::Permissions::from_mode(0o644)).unwrap();
            assert!(!status_orca_in_dir(&proc_dir, None).hook_executable);
            fs::remove_file(&hook).unwrap();
            std::os::unix::fs::symlink(dir.join("gone"), &hook).unwrap();
            let broken = status_orca_in_dir(&proc_dir, None);
            assert!(!broken.hook_ready && !broken.paired && !broken.paired_ready);
        }
        fs::remove_file(&hook).unwrap();
        fs::create_dir(&hook).unwrap();
        assert!(!status_orca_in_dir(&proc_dir, None).hook_ready);
        let _ = fs::remove_dir_all(&dir);
    }

    /// P0-07: a preset that could not be deleted is an error, never a quiet success.
    #[test]
    fn unpair_reports_presets_it_could_not_remove() {
        let dir = temp_dir("stuck");
        let hook = program(&dir, "hook");
        let proc_dir = dir.join("process");
        pair_orca_in_dir(&proc_dir, &hook).unwrap();
        // A folder in place of a preset cannot be read or deleted as a file on any platform.
        fs::remove_file(proc_dir.join(PRESET_06_FILE)).unwrap();
        fs::create_dir(proc_dir.join(PRESET_06_FILE)).unwrap();
        assert!(
            unpair_orca_in_dir(&proc_dir)
                .unwrap_err()
                .contains(PRESET_06_FILE)
        );
        assert!(remove_and_confirm(&proc_dir.join(PRESET_06_FILE)).is_err());
        assert!(proc_dir.join(MANIFEST_NAME).exists());
        fs::remove_dir(proc_dir.join(PRESET_06_FILE)).unwrap();
        unpair_orca_in_dir(&proc_dir).unwrap();
        assert_eq!(fs::read_dir(&proc_dir).unwrap().count(), 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn hook_paths_are_quoted_for_the_shell_only_when_needed() {
        assert_eq!(
            hook_command("/opt/drawplate/hook.sh").unwrap(),
            "/opt/drawplate/hook.sh"
        );
        #[cfg(unix)]
        {
            assert_eq!(
                hook_command("/My Tools/hook.sh").unwrap(),
                "'/My Tools/hook.sh'"
            );
            assert_eq!(
                hook_command("/it's/hook.sh").unwrap(),
                r"'/it'\''s/hook.sh'"
            );
        }
    }

    /// ENGINE-P1-11: `cmd` must never read a part of the hook path as a variable or a new command.
    #[test]
    fn windows_hook_paths_with_quotes_percent_signs_or_line_breaks_are_refused() {
        for (path, command) in [
            (r"C:\Drawplate\hook.cmd", r"C:\Drawplate\hook.cmd"),
            (r"C:\My Tools\hook.cmd", "\"C:\\My Tools\\hook.cmd\""),
            (r"C:\a&b\hook.cmd", "\"C:\\a&b\\hook.cmd\""),
        ] {
            assert_eq!(windows_hook_command(path).unwrap(), command);
        }
        for path in [
            r"C:\%TEMP%\hook.cmd",
            "C:\\a\" & calc & \"\\hook.cmd",
            "C:\\a\ncalc\\hook.cmd",
            "C:\\a\rcalc\\hook.cmd",
        ] {
            let error = windows_hook_command(path).unwrap_err();
            assert!(error.contains("Windows command line"), "{error}");
        }
    }

    /// ENGINE-P1-11: the pairing record is replaced as a whole, and a failed write leaves nothing.
    #[test]
    fn the_pairing_record_is_replaced_as_a_whole() {
        let dir = temp_dir("whole-record");
        let hook = program(&dir, "hook");
        let proc_dir = dir.join("process");
        let names = || -> Vec<String> {
            let mut names: Vec<String> = fs::read_dir(&proc_dir)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        };
        let expected = [MANIFEST_NAME, PRESET_04_FILE, PRESET_06_FILE];
        for _ in 0..2 {
            pair_orca_in_dir(&proc_dir, &hook).unwrap();
            assert_eq!(names(), expected);
            assert_eq!(read_manifest(&proc_dir).unwrap().files.len(), 2);
        }

        // A folder in the record's place cannot be replaced by a file.
        let record = proc_dir.join(MANIFEST_NAME);
        fs::remove_file(&record).unwrap();
        fs::create_dir(&record).unwrap();
        let error = write_whole(&record, b"{}").unwrap_err();
        assert!(error.contains(MANIFEST_NAME), "{error}");
        assert_eq!(names(), expected, "a temporary file was left behind");
        let _ = fs::remove_dir_all(&dir);
    }

    /// ENGINE-P1-11: settings that name no account, or one without a folder, do not end the search.
    #[test]
    fn unusable_account_settings_fall_back_to_the_user_folders() {
        let dir = temp_dir("account-fallback");
        let hook = program(&dir.join("scripts"), "hook");
        program(&dir, "drawplate");
        let only = dir.join("user/67890/process");
        fs::create_dir_all(&only).unwrap();
        let configs = [
            "{\"app\":{}}\n",
            "{\"app\":{\"preset_folder\":\"\"}}\n",
            "{\"app\":{\"preset_folder\":\"12345\"}}\n",
        ];
        let resolve = |config: &str| {
            fs::write(dir.join("Snapmaker_Orca.conf"), config).unwrap();
            resolve_process_dir_in(&dir)
        };
        for config in configs {
            assert_eq!(resolve(config).unwrap(), only, "{config}");
        }
        // Empty/missing preset_folder without `user/default` pairs `user/67890/process` as ready.
        fs::write(dir.join("Snapmaker_Orca.conf"), "{\"app\":{}}\n").unwrap();
        let rep = pair_orca_in_dir(&only, &hook).unwrap();
        assert!(rep.paired && rep.paired_ready, "{rep:?}");
        assert!(hook_command("/tmp/bad\nhook.sh").is_err());
        assert!(hook_command("/tmp/bad\0hook.sh").is_err());
        // Two accounts need a choice, and the local folder comes before both.
        fs::create_dir_all(dir.join("user/24680/process")).unwrap();
        for config in configs {
            assert!(resolve(config).unwrap_err().contains("--profile-dir"));
        }
        let local = dir.join("user/default/process");
        fs::create_dir_all(&local).unwrap();
        for config in configs {
            assert_eq!(resolve(config).unwrap(), local, "{config}");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pair_status_and_unpair_roundtrip_is_idempotent() {
        let dir = temp_dir("roundtrip");
        let hook = program(&dir, "orca-postprocess");
        let proc_dir = dir.join("process");

        let p1 = pair_orca_in_dir(&proc_dir, &hook).expect("pair");
        assert!(p1.paired);
        assert!(p1.hook_ready);
        assert_eq!(p1.presets.len(), 2);
        assert!(p1.presets.iter().all(|s| s.state == "installed"));

        // Verify 0.6 mm preset has zero elephant-foot brim trap and Arachne
        let raw06 = fs::read_to_string(proc_dir.join(PRESET_06_FILE)).unwrap();
        let v06: serde_json::Value = serde_json::from_str(&raw06).unwrap();
        assert_eq!(v06["elefant_foot_compensation"], "0");
        assert_eq!(v06["brim_type"], "outer_only");
        assert_eq!(v06["brim_width"], "4");
        assert_eq!(v06["brim_object_gap"], "0.06");
        assert_eq!(v06["initial_layer_line_width"], "0.72");
        assert_eq!(v06["wall_generator"], "arachne");

        let st = status_orca_in_dir(&proc_dir, Some(&hook));
        assert!(st.paired);

        let un = unpair_orca_in_dir(&proc_dir).expect("unpair");
        assert!(!un.paired);
        assert!(!proc_dir.join(PRESET_06_FILE).exists());
        assert!(!proc_dir.join(PRESET_04_FILE).exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unpair_preserves_user_modified_presets() {
        let dir = temp_dir("modified");
        let hook = program(&dir, "orca-postprocess");
        let proc_dir = dir.join("process");

        pair_orca_in_dir(&proc_dir, &hook).expect("pair");
        fs::write(proc_dir.join(PRESET_06_FILE), "{\"custom\":true}\n").unwrap();

        let st = status_orca_in_dir(&proc_dir, Some(&hook));
        assert!(!st.paired);
        assert_eq!(st.presets[0].state, "modified");
        assert_eq!(st.presets[1].state, "installed");

        let un = unpair_orca_in_dir(&proc_dir).expect("unpair");
        assert_eq!(un.presets[0].state, "modified");
        assert!(proc_dir.join(PRESET_06_FILE).exists());
        assert!(!proc_dir.join(PRESET_04_FILE).exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_process_dir_prefers_signed_in_orca_account_over_default_folder() {
        let dir = temp_dir("signed-in-account");
        let hook = program(&dir.join("scripts"), "hook");
        program(&dir, "drawplate");
        fs::create_dir_all(dir.join("user/default/process")).unwrap();
        fs::create_dir_all(dir.join("user/12345")).unwrap();
        fs::write(
            dir.join("Snapmaker_Orca.conf"),
            "{\"app\":{\"preset_folder\":\"12345\"}}\n# MD5 checksum 00\n",
        )
        .unwrap();

        let resolved = resolve_process_dir_in(&dir).unwrap();
        assert_eq!(resolved, dir.join("user/12345/process"));
        let rep = pair_orca_in_dir(&resolved, &hook).unwrap();
        assert!(rep.paired && rep.paired_ready);
        assert_eq!(rep.active_account.as_deref(), Some("12345"));

        fs::write(
            dir.join("Snapmaker_Orca.conf"),
            "{\"app\":{\"preset_folder\":\"../outside\"}}\n",
        )
        .unwrap();
        assert_eq!(
            resolve_process_dir_in(&dir).unwrap(),
            dir.join("user/default/process")
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
