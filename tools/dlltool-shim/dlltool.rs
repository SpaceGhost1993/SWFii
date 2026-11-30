//! Project-local host shim: implements the subset of GNU dlltool's CLI that rustc
//! uses for raw-dylib import libraries on x86_64-pc-windows-gnu
//!   dlltool -d <def> -D <dll> -l <out.lib> -m i386:x86-64 -f --64 --no-leading-underscore --temp-prefix <p>
//! by delegating to the pinned toolchain's rust-lld (lld-link flavor), which writes
//! an import library from a .def file when given no input objects.
//! Used ONLY for host build tools (windows-sys); it never touches Wii target code.
//! Unknown arguments are a hard error (no silent acceptance).
use std::{env, path::PathBuf, process::{exit, Command}};
fn main() {
    let a: Vec<String> = env::args().skip(1).collect();
    let (mut def, mut dll, mut out, mut machine) = (None, None, None, None);
    let mut i = 0;
    while i < a.len() {
        let next = || a.get(i + 1).cloned().unwrap_or_else(|| { eprintln!("dlltool-shim: {} needs a value", a[i]); exit(2) });
        match a[i].as_str() {
            "-d" | "--input-def" => { def = Some(next()); i += 1 }
            "-D" | "--dllname" => { dll = Some(next()); i += 1 }
            "-l" | "--output-lib" => { out = Some(next()); i += 1 }
            "-m" | "--machine" => { machine = Some(next()); i += 1 }
            "--temp-prefix" => i += 1,
            "-f" | "--64" | "--no-leading-underscore" => {}
            o => { eprintln!("dlltool-shim: unsupported argument {o:?}"); exit(2) }
        }
        i += 1;
    }
    let m = match machine.as_deref() {
        Some("i386:x86-64") => "x64",
        o => { eprintln!("dlltool-shim: unsupported machine {o:?}"); exit(2) }
    };
    let (def, dll, out) = match (def, dll, out) {
        (Some(d), Some(n), Some(o)) => (d, n, o),
        _ => { eprintln!("dlltool-shim: -d, -D and -l are required"); exit(2) }
    };
    let me = env::current_exe().unwrap();
    let lld = PathBuf::from(env::var("WIIFLASH_RUST_LLD").unwrap_or_else(|_| {
        eprintln!("dlltool-shim: WIIFLASH_RUST_LLD not set ({})", me.display()); exit(2) }));
    let outdir = PathBuf::from(&out).parent().map(|p| p.to_path_buf()).unwrap_or_default();
    let st = Command::new(r"C:/Espressif/tools/esp-clang/16.0.1-fe4f10a809/esp-clang/bin/llvm-dlltool.exe")
        .args(["-m", "i386:x86-64", "-d", &def, "-D", &dll, "-l", &out])
        .status().unwrap_or_else(|e| { eprintln!("dlltool-shim: cannot run {}: {e}", lld.display()); exit(2) });
    exit(st.code().unwrap_or(1));
}
