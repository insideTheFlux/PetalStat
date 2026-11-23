//! Display adapters through the display driver's kernel interface (`D3DKMT*`), the way Task Manager reads them. No
//! admin rights, no vendor library, nothing to install. Two questions, neither in the original (both added at the
//! user's request):
//! - the GPU temperature (`KMTQAITYPE_ADAPTERPERFDATA`, WDDM 2.4 and later). A driver that does not report one
//!   leaves it at 0, which is read as missing, never as 0 °C;
//! - which adapters are software renderers (`KMTQAITYPE_ADAPTERTYPE`), so GPU load can leave them out.
#![allow(unsafe_code)]

use crate::error::{Error, Result};
use windows::Wdk::Graphics::Direct3D::{
    D3DKMT_ADAPTER_PERFDATA, D3DKMT_ADAPTERINFO, D3DKMT_ADAPTERTYPE, D3DKMT_CLOSEADAPTER,
    D3DKMT_ENUMADAPTERS2, D3DKMT_QUERYADAPTERINFO, D3DKMTCloseAdapter, D3DKMTEnumAdapters2,
    D3DKMTQueryAdapterInfo, KMTQAITYPE_ADAPTERPERFDATA, KMTQAITYPE_ADAPTERTYPE, KMTQUERYADAPTERINFOTYPE,
};
use windows::Win32::Foundation::LUID;

/// Adapters asked about at most (a PC has a handful, Windows adds a software one).
const MAX_ADAPTERS: usize = 16;
/// Hotter than this is a misread.
const MAX_CELSIUS: f32 = 150.0;
/// `SoftwareDevice` in `D3DKMT_ADAPTERTYPE`: bit 2, after `RenderSupported` and `DisplaySupported`.
const SOFTWARE_DEVICE: u32 = 1 << 2;

fn err(what: &str, e: &windows::core::Error) -> Error {
    Error::Sensor(format!("display adapters: {what}: {}", e.message()))
}

/// The adapters from `D3DKMTEnumAdapters2`; their handles are closed on drop.
struct OpenAdapters(Vec<D3DKMT_ADAPTERINFO>);

impl Drop for OpenAdapters {
    fn drop(&mut self) {
        for info in &self.0 {
            let close = D3DKMT_CLOSEADAPTER {
                hAdapter: info.hAdapter,
            };
            // SAFETY: `hAdapter` was opened by `D3DKMTEnumAdapters2` and is closed exactly once, here.
            let _ = unsafe { D3DKMTCloseAdapter(&close) };
        }
    }
}

/// Every adapter, opened.
fn open() -> Result<OpenAdapters> {
    let mut sizing = D3DKMT_ENUMADAPTERS2 {
        NumAdapters: 0,
        pAdapters: std::ptr::null_mut(),
    };
    // SAFETY: with a null array Windows only writes the number of adapters into `sizing`.
    unsafe { D3DKMTEnumAdapters2(&mut sizing) }
        .ok()
        .map_err(|e| err("count adapters", &e))?;
    let room = (sizing.NumAdapters as usize).min(MAX_ADAPTERS);
    let mut infos = vec![D3DKMT_ADAPTERINFO::default(); room];
    let mut list = D3DKMT_ENUMADAPTERS2 {
        NumAdapters: u32::try_from(room).unwrap_or(0),
        pAdapters: infos.as_mut_ptr(),
    };
    // SAFETY: `infos` has room for `NumAdapters` entries and outlives the call. Windows opens a handle for each entry
    // it fills and sets `NumAdapters` to that number; `OpenAdapters` closes them.
    unsafe { D3DKMTEnumAdapters2(&mut list) }
        .ok()
        .map_err(|e| err("list adapters", &e))?;
    infos.truncate((list.NumAdapters as usize).min(room));
    Ok(OpenAdapters(infos))
}

/// Asks the driver one question about an open adapter; `T` must be the structure that `kind` fills.
fn query<T: Default>(handle: u32, kind: KMTQUERYADAPTERINFOTYPE) -> Option<T> {
    let mut data = T::default();
    let mut query = D3DKMT_QUERYADAPTERINFO {
        hAdapter: handle,
        Type: kind,
        pPrivateDriverData: std::ptr::from_mut(&mut data).cast(),
        PrivateDriverDataSize: u32::try_from(std::mem::size_of::<T>()).ok()?,
    };
    // SAFETY: `handle` is open; `pPrivateDriverData` points at `data`, which is exactly `PrivateDriverDataSize` bytes
    // and outlives the call. The callers pair each `kind` with its documented structure (for the performance data,
    // `PhysicalAdapterIndex` 0 asks for the first, usually only, physical GPU).
    unsafe { D3DKMTQueryAdapterInfo(&mut query) }.ok().ok()?;
    Some(data)
}

/// The hottest temperature any display adapter reports, in °C. `None` when none reports one.
pub fn hottest() -> Option<f32> {
    open()
        .ok()?
        .0
        .iter()
        .filter_map(|info| query::<D3DKMT_ADAPTER_PERFDATA>(info.hAdapter, KMTQAITYPE_ADAPTERPERFDATA))
        .filter_map(celsius)
        .reduce(f32::max)
}

/// The software adapters (such as the Microsoft Basic Render Driver), named as the GPU performance counters name
/// them: `luid_0x<high>_0x<low>`, lower case. Empty when the driver cannot be asked.
pub fn software_adapters() -> Vec<String> {
    let Ok(adapters) = open() else {
        return Vec::new();
    };
    adapters
        .0
        .iter()
        .filter(|info| {
            query::<D3DKMT_ADAPTERTYPE>(info.hAdapter, KMTQAITYPE_ADAPTERTYPE)
                // SAFETY: both members of the union are views of the same 32 flag bits.
                .is_some_and(|t| unsafe { t.Anonymous.Value } & SOFTWARE_DEVICE != 0)
        })
        .map(|info| pdh_luid(info.AdapterLuid))
        .collect()
}

/// An adapter's LUID as the GPU performance counters write it (`luid_0x00000000_0x0001a2b3`).
fn pdh_luid(luid: LUID) -> String {
    format!(
        "luid_0x{:08x}_0x{:08x}",
        luid.HighPart.cast_unsigned(),
        luid.LowPart
    )
}

/// °C from the driver's tenths of a degree; 0 means "not reported".
fn celsius(data: D3DKMT_ADAPTER_PERFDATA) -> Option<f32> {
    let c = data.Temperature as f32 / 10.0;
    (data.Temperature > 0 && c <= MAX_CELSIUS).then_some(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_temperature(deci: u32) -> D3DKMT_ADAPTER_PERFDATA {
        D3DKMT_ADAPTER_PERFDATA {
            Temperature: deci,
            ..Default::default()
        }
    }

    #[test]
    fn temperature_is_in_tenths_and_zero_is_missing() {
        assert_eq!(celsius(with_temperature(415)), Some(41.5));
        assert_eq!(
            celsius(with_temperature(0)),
            None,
            "the driver does not report one"
        );
        assert_eq!(celsius(with_temperature(5000)), None, "500 °C is a misread");
    }

    #[test]
    fn luids_are_written_as_the_performance_counters_write_them() {
        let luid = LUID {
            LowPart: 0x0001_3812,
            HighPart: 0,
        };
        assert_eq!(pdh_luid(luid), "luid_0x00000000_0x00013812");
        let high = LUID {
            LowPart: 0xABCD,
            HighPart: -1,
        };
        assert_eq!(pdh_luid(high), "luid_0xffffffff_0x0000abcd");
    }

    #[test]
    #[ignore = "asks the real display driver (read-only queries, as Task Manager makes)"]
    fn reads_the_display_driver() {
        println!("hottest adapter: {:?}", hottest());
        println!("software adapters: {:?}", software_adapters());
    }
}
