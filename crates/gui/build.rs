use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "windows" {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let assets_dir = manifest_dir
        .join("..")
        .join("..")
        .join("assets")
        .canonicalize()
        .unwrap_or_else(|_| manifest_dir.join("..").join("..").join("assets"));
    let ico_path = assets_dir.join("windust-icon.ico");

    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={}", ico_path.display());

    if !ico_path.is_file() {
        panic!("missing Windows icon asset: {}", ico_path.display());
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let rc_path = out_dir.join("windust-gui.rc");
    let rc_contents = render_rc(
        "WinDust GUI - Transactional Windows 11 Optimizer",
        "windust-gui",
        "windust-gui.exe",
    );
    fs::write(&rc_path, rc_contents).expect("failed to write windust-gui.rc");

    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let target_arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_else(|_| "x86_64".to_owned());

    let compiled_res = if target_env == "msvc" {
        compile_msvc_rc(
            &rc_path,
            &out_dir.join("windust-gui.res"),
            &assets_dir,
            &target_arch,
        )
    } else {
        compile_gnu_windres(&rc_path, &out_dir.join("windust-gui-res.o"), &assets_dir)
    };

    println!(
        "cargo:rustc-link-arg-bin=windust-gui={}",
        compiled_res.display()
    );
}

fn render_rc(description: &str, internal_name: &str, original_filename: &str) -> String {
    let major = env::var("CARGO_PKG_VERSION_MAJOR").unwrap_or_else(|_| "0".to_owned());
    let minor = env::var("CARGO_PKG_VERSION_MINOR").unwrap_or_else(|_| "0".to_owned());
    let patch = env::var("CARGO_PKG_VERSION_PATCH").unwrap_or_else(|_| "0".to_owned());
    let version =
        env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| format!("{major}.{minor}.{patch}"));

    format!(
        "1 ICON \"windust-icon.ico\"\n\
         \n\
         1 VERSIONINFO\n\
         FILEVERSION {major},{minor},{patch},0\n\
         PRODUCTVERSION {major},{minor},{patch},0\n\
         FILEOS 0x40004\n\
         FILETYPE 0x1\n\
         BEGIN\n\
           BLOCK \"StringFileInfo\"\n\
           BEGIN\n\
             BLOCK \"040904B0\"\n\
             BEGIN\n\
               VALUE \"FileDescription\", \"{description}\"\n\
               VALUE \"FileVersion\", \"{version}\"\n\
               VALUE \"InternalName\", \"{internal_name}\"\n\
               VALUE \"LegalCopyright\", \"MIT License\"\n\
               VALUE \"OriginalFilename\", \"{original_filename}\"\n\
               VALUE \"ProductName\", \"WinDust\"\n\
               VALUE \"ProductVersion\", \"{version}\"\n\
             END\n\
           END\n\
           BLOCK \"VarFileInfo\"\n\
           BEGIN\n\
             VALUE \"Translation\", 0x0409, 1200\n\
           END\n\
         END\n"
    )
}

fn strip_extended_prefix(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    if let Some(stripped) = raw.strip_prefix(r"\\?\") {
        PathBuf::from(stripped)
    } else {
        path.to_path_buf()
    }
}

fn compile_gnu_windres(rc_path: &Path, obj_path: &Path, include_dir: &Path) -> PathBuf {
    let inc = strip_extended_prefix(include_dir);
    let candidates = [
        "windres",
        "windres.exe",
        "x86_64-w64-mingw32-windres",
        "llvm-windres",
    ];
    for tool in candidates {
        let status = Command::new(tool)
            .arg("-I")
            .arg(&inc)
            .arg("--input")
            .arg(rc_path)
            .arg("--output")
            .arg(obj_path)
            .arg("--output-format=coff")
            .status();
        if let Ok(st) = status {
            if st.success() {
                return obj_path.to_path_buf();
            }
            panic!(
                "{tool} failed to compile {} (exit: {st})",
                rc_path.display()
            );
        }
    }
    panic!(
        "could not find MinGW windres on PATH (expected windres.exe in %LOCALAPPDATA%\\WinLibs\\mingw64\\bin)"
    );
}

fn compile_msvc_rc(
    rc_path: &Path,
    res_path: &Path,
    include_dir: &Path,
    target_arch: &str,
) -> PathBuf {
    let inc = strip_extended_prefix(include_dir);
    let rc_exe = find_msvc_rc_exe(target_arch)
        .expect("could not find Windows SDK rc.exe (or llvm-rc) for MSVC build");

    let status = Command::new(&rc_exe)
        .arg("/nologo")
        .arg("/i")
        .arg(&inc)
        .arg("/fo")
        .arg(res_path)
        .arg(rc_path)
        .status()
        .unwrap_or_else(|err| panic!("failed to invoke {}: {err}", rc_exe.display()));

    if !status.success() {
        panic!(
            "{} failed to compile {} (exit: {status})",
            rc_exe.display(),
            rc_path.display()
        );
    }
    res_path.to_path_buf()
}

fn find_msvc_rc_exe(target_arch: &str) -> Option<PathBuf> {
    if Command::new("rc.exe").arg("/?").output().is_ok() {
        return Some(PathBuf::from("rc.exe"));
    }

    let sdk_arch = match target_arch {
        "x86" => "x86",
        "aarch64" => "arm64",
        _ => "x64",
    };

    let mut roots = Vec::new();
    if let Some(sdk) = env::var_os("WindowsSdkDir") {
        roots.push(PathBuf::from(sdk).join("bin"));
    }
    roots.push(PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\bin"));
    roots.push(PathBuf::from(r"C:\Program Files\Windows Kits\10\bin"));

    for root in roots {
        if !root.is_dir() {
            continue;
        }
        let mut versions: Vec<PathBuf> = fs::read_dir(&root)
            .ok()?
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        versions.sort();
        versions.reverse();

        for ver_dir in versions {
            let candidate = ver_dir.join(sdk_arch).join("rc.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        let direct = root.join(sdk_arch).join("rc.exe");
        if direct.is_file() {
            return Some(direct);
        }
    }

    if Command::new("llvm-rc").arg("/?").output().is_ok() {
        return Some(PathBuf::from("llvm-rc"));
    }
    None
}
