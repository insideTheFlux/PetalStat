//! PawnIO (<https://pawnio.eu>): a signed kernel driver that runs small signed modules for hardware access, the
//! WinRing0 replacement that hardware monitors now use. Not in the original; added at the user's request.
//!
//! - Nothing of PawnIO is bundled. The installed `PawnIOLib.dll` is loaded by full path at run time from PawnIO's
//!   install folder (its uninstall entry, else `%ProgramFiles%\PawnIO`; both are writable by admins only).
//! - Module blobs (LGPL, signed by PawnIO's author; the official driver runs nothing else) are read from
//!   `data\pawnio\<name>.bin`, which the user supplies.
//! - Only an elevated process can open PawnIO. Without one, every call here is an error value and the caller falls
//!   back to HWiNFO or "n/a".
//!
//! `unsafe` covers loading the library, resolving its four functions and calling them; the temperature arithmetic
//! and the CPU check are safe code with tests.
#![allow(unsafe_code)]

use crate::error::{Error, Result};
use std::ffi::CStr;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{FreeLibrary, HANDLE, HMODULE};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
use windows::core::{HRESULT, HSTRING, PCSTR, PCWSTR, w};

/// Largest module blob accepted (the official ones are a few KiB).
const MAX_BLOB: u64 = 1024 * 1024;

/// Intel MSRs read here. Both are on the IntelMSR module's read list.
const MSR_TEMPERATURE_TARGET: u64 = 0x1A2;
const IA32_PACKAGE_THERM_STATUS: u64 = 0x1B1;

/// What `GetProcAddress` returns.
type Farproc = unsafe extern "system" fn() -> isize;
/// Signatures from the installed `PawnIOLib.h` (`STDAPICALLTYPE`, which is the "system" ABI on x64).
type OpenFn = unsafe extern "system" fn(*mut HANDLE) -> HRESULT;
type LoadFn = unsafe extern "system" fn(HANDLE, *const u8, usize) -> HRESULT;
type ExecuteFn =
    unsafe extern "system" fn(HANDLE, PCSTR, *const u64, usize, *mut u64, usize, *mut usize) -> HRESULT;
type CloseFn = unsafe extern "system" fn(HANDLE) -> HRESULT;

pub(super) fn err(what: impl std::fmt::Display) -> Error {
    Error::Sensor(format!("PawnIO: {what}"))
}

/// A loaded DLL, freed on drop.
#[derive(Debug)]
struct Module(HMODULE);

impl Drop for Module {
    fn drop(&mut self) {
        // SAFETY: the module came from a successful `LoadLibraryExW` and is freed exactly once, here.
        let _ = unsafe { FreeLibrary(self.0) };
    }
}

impl Module {
    fn symbol(&self, name: &CStr) -> Result<Farproc> {
        // SAFETY: `self.0` is a loaded module and `name` is NUL-terminated for the length of the call.
        unsafe { GetProcAddress(self.0, PCSTR(name.as_ptr().cast())) }
            .ok_or_else(|| err(format!("PawnIOLib.dll has no {}", name.to_string_lossy())))
    }
}

/// `PawnIOLib.dll` and the four functions used.
#[derive(Debug)]
struct Library {
    open: OpenFn,
    load: LoadFn,
    execute: ExecuteFn,
    close: CloseFn,
    /// Kept only to stay loaded; last field, so it is dropped after the function pointers into it.
    _module: Module,
}

impl Library {
    fn load(path: &Path) -> Result<Self> {
        if !path.is_absolute() {
            return Err(err(format!("library path is not absolute: {}", path.display())));
        }
        let wide = HSTRING::from(path.as_os_str());
        // SAFETY: `wide` is a NUL-terminated absolute path that outlives the call. The search flags resolve the
        // DLL's own imports from its folder and System32 only, never the working directory or PATH (the process
        // may be elevated).
        let module = unsafe {
            LoadLibraryExW(
                &wide,
                None,
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        }
        .map_err(|e| err(format!("{}: {}", path.display(), e.message())))?;
        let module = Module(module);
        let open = module.symbol(c"pawnio_open")?;
        let load = module.symbol(c"pawnio_load")?;
        let execute = module.symbol(c"pawnio_execute")?;
        let close = module.symbol(c"pawnio_close")?;
        // SAFETY: each pointer is the export of that name in PawnIOLib.dll, whose header declares exactly the
        // signatures of `OpenFn`, `LoadFn`, `ExecuteFn` and `CloseFn`. The module stays loaded while `Library`
        // lives, and `Library` owns it.
        unsafe {
            Ok(Self {
                open: std::mem::transmute::<Farproc, OpenFn>(open),
                load: std::mem::transmute::<Farproc, LoadFn>(load),
                execute: std::mem::transmute::<Farproc, ExecuteFn>(execute),
                close: std::mem::transmute::<Farproc, CloseFn>(close),
                _module: module,
            })
        }
    }
}

/// Where the installed `PawnIOLib.dll` is.
fn library_path() -> Result<PathBuf> {
    install_dir()
        .or_else(|| std::env::var_os("ProgramFiles").map(|dir| PathBuf::from(dir).join("PawnIO")))
        .map(|dir| dir.join("PawnIOLib.dll"))
        .ok_or_else(|| err("not installed"))
}

/// `InstallLocation` from PawnIO's uninstall entry, as PawnIO's documentation suggests.
fn install_dir() -> Option<PathBuf> {
    hklm_string(
        w!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\PawnIO"),
        w!("InstallLocation"),
    )
    .map(PathBuf::from)
}

/// A non-empty string value under `HKEY_LOCAL_MACHINE`, or `None`.
pub(super) fn hklm_string(subkey: PCWSTR, value: PCWSTR) -> Option<std::ffi::OsString> {
    let mut buf = [0u16; 1024];
    let mut bytes = u32::try_from(std::mem::size_of_val(&buf)).ok()?;
    // SAFETY: `subkey` and `value` are NUL-terminated (callers pass `w!` literals); `buf` is writable for `bytes`
    // bytes and `bytes` receives the size written. RRF_RT_REG_SZ makes Windows NUL-terminate the string.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            subkey,
            value,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    status.ok().ok()?;
    let units = buf.get(..(bytes as usize / 2).min(buf.len()))?;
    let end = units.iter().position(|&c| c == 0).unwrap_or(units.len());
    let text = std::ffi::OsString::from_wide(units.get(..end)?);
    (!text.is_empty()).then_some(text)
}

/// An open PawnIO executor with a module loaded. Closed on drop, then the library is freed.
#[derive(Debug)]
pub struct Session {
    handle: HANDLE,
    lib: Library,
}

// SAFETY: the handle is a kernel file handle, usable from any thread, and the library is process-wide. The Windows
// platform keeps the session behind a Mutex, so calls never overlap.
unsafe impl Send for Session {}

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: the handle came from a successful `pawnio_open` and is closed exactly once, here, while the
        // library is still loaded (fields drop after this).
        let _ = unsafe { (self.lib.close)(self.handle) };
    }
}

impl Session {
    /// Opens PawnIO and loads `blob` into it.
    pub fn open(blob: &[u8]) -> Result<Self> {
        let lib = Library::load(&library_path()?)?;
        let mut handle = HANDLE::default();
        // SAFETY: `open` has the declared signature; `handle` is a valid out-pointer for the call.
        unsafe { (lib.open)(&mut handle) }
            .ok()
            .map_err(|e| err(format!("open: {}", e.message())))?;
        let session = Self { handle, lib };
        // SAFETY: the handle is open; `blob` is a live slice and its exact length is passed with it.
        unsafe { (session.lib.load)(session.handle, blob.as_ptr(), blob.len()) }
            .ok()
            .map_err(|e| err(format!("load module: {}", e.message())))?;
        Ok(session)
    }

    /// Runs `name` in the loaded module. Returns how many output entries it wrote.
    pub fn execute(&self, name: &CStr, input: &[u64], output: &mut [u64]) -> Result<usize> {
        let mut written = 0usize;
        // SAFETY: the handle is open; `name` is NUL-terminated; `input` and `output` are live slices whose lengths
        // are passed in entries, as PawnIOLib.h counts them; `written` is a valid out-pointer.
        unsafe {
            (self.lib.execute)(
                self.handle,
                PCSTR(name.as_ptr().cast()),
                input.as_ptr(),
                input.len(),
                output.as_mut_ptr(),
                output.len(),
                &mut written,
            )
        }
        .ok()
        .map_err(|e| err(format!("{}: {}", name.to_string_lossy(), e.message())))?;
        Ok(written.min(output.len()))
    }
}

/// Reads `pawnio\<file>` from the first data folder that has it.
pub fn module_blob(roots: &[PathBuf], file: &str) -> Result<Vec<u8>> {
    let path = roots
        .iter()
        .map(|root| root.join("pawnio").join(file))
        .find(|path| path.is_file())
        .ok_or_else(|| err(format!(r"{file} not found in data\pawnio")))?;
    let size = std::fs::metadata(&path)
        .map_err(|e| err(format!("{}: {e}", path.display())))?
        .len();
    if size == 0 || size > MAX_BLOB {
        return Err(err(format!("{}: unexpected size {size}", path.display())));
    }
    std::fs::read(&path).map_err(|e| err(format!("{}: {e}", path.display())))
}

/// The CPU package temperature from Intel's digital thermal sensor, through PawnIO's IntelMSR module.
#[derive(Debug)]
pub struct IntelPackageTemp {
    session: Session,
    tjmax: u8,
}

impl IntelPackageTemp {
    /// Checks the CPU, loads `IntelMSR.bin` from the data folders and reads TjMax once. `Ok(None)` when this CPU
    /// has no Intel package sensor (no point asking again); `Err` for anything that may change (PawnIO, the file).
    pub fn open(roots: &[PathBuf]) -> Result<Option<Self>> {
        if !cpu_has_package_sensor() {
            return Ok(None);
        }
        let session = Session::open(&module_blob(roots, "IntelMSR.bin")?)?;
        let tjmax =
            tjmax(read_msr(&session, MSR_TEMPERATURE_TARGET)?).ok_or_else(|| err("TjMax out of range"))?;
        Ok(Some(Self { session, tjmax }))
    }

    /// The package temperature in °C.
    pub fn read_c(&self) -> Result<f32> {
        Ok(package_temp_c(
            self.tjmax,
            read_msr(&self.session, IA32_PACKAGE_THERM_STATUS)?,
        ))
    }
}

fn read_msr(session: &Session, msr: u64) -> Result<u64> {
    let mut out = [0u64; 1];
    match session.execute(c"ioctl_read_msr", &[msr], &mut out)? {
        0 => Err(err(format!("MSR {msr:#x}: no value returned"))),
        _ => Ok(out[0]),
    }
}

/// Whether this CPU reports a package temperature: Intel, with the digital thermal sensor (CPUID.06H:EAX bit 0)
/// and package thermal management (bit 6). Checked before any MSR is read, so no unsupported MSR is touched.
#[cfg(target_arch = "x86_64")]
fn cpu_has_package_sensor() -> bool {
    use std::arch::x86_64::__cpuid;
    let leaf0 = __cpuid(0);
    let vendor: Vec<u8> = [leaf0.ebx, leaf0.edx, leaf0.ecx]
        .iter()
        .flat_map(|r| r.to_le_bytes())
        .collect();
    let leaf6 = if leaf0.eax >= 6 { __cpuid(6).eax } else { 0 };
    package_sensor(&vendor, leaf0.eax, leaf6)
}

#[cfg(not(target_arch = "x86_64"))]
fn cpu_has_package_sensor() -> bool {
    false
}

#[cfg(any(target_arch = "x86_64", test))]
fn package_sensor(vendor: &[u8], max_leaf: u32, leaf6_eax: u32) -> bool {
    vendor == b"GenuineIntel" && max_leaf >= 6 && leaf6_eax & 1 != 0 && leaf6_eax & (1 << 6) != 0
}

/// TjMax in °C from MSR_TEMPERATURE_TARGET bits 23:16; `None` outside a plausible 50..=150.
fn tjmax(target: u64) -> Option<u8> {
    let t = ((target >> 16) & 0xFF) as u8;
    (50..=150).contains(&t).then_some(t)
}

/// TjMax minus the digital readout in IA32_PACKAGE_THERM_STATUS bits 22:16.
fn package_temp_c(tjmax: u8, status: u64) -> f32 {
    f32::from(tjmax) - ((status >> 16) & 0x7F) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tjmax_comes_from_bits_23_to_16() {
        assert_eq!(tjmax(0x0064_0000), Some(100));
        assert_eq!(tjmax(0xFF5F_1234), Some(95));
        assert_eq!(tjmax(0), None);
        assert_eq!(tjmax(0x00C8_0000), None, "200 °C is not a real TjMax");
    }

    #[test]
    fn package_temperature_is_tjmax_minus_the_readout() {
        assert_eq!(package_temp_c(100, 60 << 16), 40.0);
        // Status and log bits around the readout are ignored.
        assert_eq!(
            package_temp_c(100, (1 << 31) | (0x7F << 24) | (25 << 16) | 0xFFFF),
            75.0
        );
        assert_eq!(package_temp_c(90, 0), 90.0);
    }

    #[test]
    fn only_intel_with_both_sensor_bits_qualifies() {
        let both = 1 | (1 << 6);
        assert!(package_sensor(b"GenuineIntel", 13, both));
        assert!(!package_sensor(b"AuthenticAMD", 13, both));
        assert!(
            !package_sensor(b"GenuineIntel", 13, 1),
            "no package thermal management"
        );
        assert!(
            !package_sensor(b"GenuineIntel", 13, 1 << 6),
            "no digital thermal sensor"
        );
        assert!(!package_sensor(b"GenuineIntel", 5, both), "leaf 6 not available");
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("petalstat-pawnio-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn module_blob_is_found_in_the_first_root_that_has_it() {
        let base = scratch("find");
        let (a, b) = (base.join("a"), base.join("b"));
        std::fs::create_dir_all(a.join("pawnio")).unwrap();
        std::fs::create_dir_all(b.join("pawnio")).unwrap();
        std::fs::write(b.join("pawnio").join("IntelMSR.bin"), b"second").unwrap();
        assert_eq!(
            module_blob(&[a.clone(), b.clone()], "IntelMSR.bin").unwrap(),
            b"second"
        );
        std::fs::write(a.join("pawnio").join("IntelMSR.bin"), b"first").unwrap();
        assert_eq!(module_blob(&[a, b], "IntelMSR.bin").unwrap(), b"first");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn missing_empty_or_huge_blobs_are_errors() {
        let base = scratch("bad");
        let dir = base.join("pawnio");
        std::fs::create_dir_all(&dir).unwrap();
        assert!(module_blob(std::slice::from_ref(&base), "IntelMSR.bin").is_err());
        std::fs::write(dir.join("Empty.bin"), b"").unwrap();
        assert!(module_blob(std::slice::from_ref(&base), "Empty.bin").is_err());
        std::fs::write(dir.join("Huge.bin"), vec![0u8; MAX_BLOB as usize + 1]).unwrap();
        assert!(module_blob(std::slice::from_ref(&base), "Huge.bin").is_err());
        assert!(module_blob(&[], "IntelMSR.bin").is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_relative_library_path_is_refused() {
        assert!(Library::load(Path::new("PawnIOLib.dll")).is_err());
    }

    #[test]
    #[ignore = r"needs PawnIO installed, an elevated test process and data\pawnio\IntelMSR.bin"]
    fn reads_a_plausible_package_temperature() {
        let roots = crate::theme::frames::data_roots();
        let source = IntelPackageTemp::open(&roots).unwrap().unwrap();
        let c = source.read_c().unwrap();
        println!("TjMax {} °C, package {c} °C", source.tjmax);
        assert!((5.0..=110.0).contains(&c), "{c}");
    }
}
