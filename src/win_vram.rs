use std::collections::HashMap;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::ptr::null_mut;

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
use windows::Win32::System::Performance::{
    PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_LARGE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA,
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
    PdhOpenQueryW,
};
use windows::core::PCWSTR;

const NVIDIA_VENDOR_ID: u32 = 0x10DE;
const DEDICATED_COUNTER: &str = r"\GPU Process Memory(*)\Dedicated Usage";
const SHARED_COUNTER: &str = r"\GPU Process Memory(*)\Shared Usage";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PdhGpuInstance {
    pub pid: u32,
    pub luid_high: u32,
    pub luid_low: u32,
    pub phys_index: u32,
}

pub fn parse_pdh_gpu_instance(instance: &str) -> Option<PdhGpuInstance> {
    let rest = instance.strip_prefix("pid_")?;
    let (pid_str, after_pid) = rest.split_once("_luid_0x")?;
    let pid = pid_str.parse::<u32>().ok()?;
    let (high_str, after_high) = after_pid.split_once("_0x")?;
    let luid_high = u32::from_str_radix(high_str, 16).ok()?;
    let (low_str, phys_str) = after_high.split_once("_phys_")?;
    let luid_low = u32::from_str_radix(low_str, 16).ok()?;
    let phys_index = phys_str.parse::<u32>().ok()?;

    Some(PdhGpuInstance {
        pid,
        luid_high,
        luid_low,
        phys_index,
    })
}

fn to_wide_null(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

pub fn find_nvidia_adapter_luids() -> Vec<(u32, u32)> {
    let mut luids = Vec::new();
    // SAFETY: CreateDXGIFactory1 initializes a standard COM DXGI factory with no aliased pointers.
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
        return luids;
    };

    let mut idx = 0u32;
    loop {
        // SAFETY: EnumAdapters1 returns Err when idx reaches the end of adapters.
        let adapter = match unsafe { factory.EnumAdapters1(idx) } {
            Ok(a) => a,
            Err(_) => break,
        };
        idx = idx.saturating_add(1);
        // SAFETY: GetDesc1 reads the immutable descriptor of a valid IDXGIAdapter1.
        if let Ok(desc) = unsafe { adapter.GetDesc1() }
            && desc.VendorId == NVIDIA_VENDOR_ID
        {
            luids.push((desc.AdapterLuid.HighPart as u32, desc.AdapterLuid.LowPart));
        }
    }
    luids
}

struct PdhQueryHandle(PDH_HQUERY);

impl Drop for PdhQueryHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Handle was opened by PdhOpenQueryW and is closed exactly once on drop.
            let _ = unsafe { PdhCloseQuery(self.0) };
        }
    }
}

pub struct PdhVramReader {
    query: PdhQueryHandle,
    ded_counter: PDH_HCOUNTER,
    shr_counter: PDH_HCOUNTER,
}

impl PdhVramReader {
    pub fn new() -> Result<Self, String> {
        let mut raw_query = PDH_HQUERY::default();
        // SAFETY: Passing null data source opens a live PDH query handle written to raw_query.
        let status = unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut raw_query) };
        if status != ERROR_SUCCESS.0 {
            return Err(format!("PdhOpenQueryW failed: 0x{status:08x}"));
        }
        let query = PdhQueryHandle(raw_query);

        let ded_path = to_wide_null(DEDICATED_COUNTER);
        let shr_path = to_wide_null(SHARED_COUNTER);
        let mut ded_counter = PDH_HCOUNTER::default();
        let mut shr_counter = PDH_HCOUNTER::default();

        // SAFETY: ded_path and shr_path are valid NUL-terminated UTF-16 strings; handles are valid.
        let s_ded = unsafe {
            PdhAddEnglishCounterW(query.0, PCWSTR(ded_path.as_ptr()), 0, &mut ded_counter)
        };
        if s_ded != ERROR_SUCCESS.0 {
            return Err(format!("PdhAddEnglishCounterW(Dedicated) failed: 0x{s_ded:08x}"));
        }
        let s_shr = unsafe {
            PdhAddEnglishCounterW(query.0, PCWSTR(shr_path.as_ptr()), 0, &mut shr_counter)
        };
        if s_shr != ERROR_SUCCESS.0 {
            return Err(format!("PdhAddEnglishCounterW(Shared) failed: 0x{s_shr:08x}"));
        }

        Ok(Self {
            query,
            ded_counter,
            shr_counter,
        })
    }

    pub fn query(&mut self, nvidia_luids: &[(u32, u32)]) -> Result<HashMap<u32, (u64, u64)>, String> {
        // SAFETY: Valid open PDH query with registered counters.
        let collect_status = unsafe { PdhCollectQueryData(self.query.0) };
        if collect_status != ERROR_SUCCESS.0 {
            return Err(format!("PdhCollectQueryData failed: 0x{collect_status:08x}"));
        }

        let mut result: HashMap<u32, (u64, u64)> = HashMap::new();
        for (counter, is_dedicated) in [(self.ded_counter, true), (self.shr_counter, false)] {
            let samples = read_counter_array(counter)?;
            for (instance, value) in samples {
                if value == 0 {
                    continue;
                }
                let Some(parsed) = parse_pdh_gpu_instance(&instance) else {
                    continue;
                };
                if !nvidia_luids.is_empty()
                    && !nvidia_luids.contains(&(parsed.luid_high, parsed.luid_low))
                {
                    continue;
                }
                let entry = result.entry(parsed.pid).or_insert((0, 0));
                if is_dedicated {
                    entry.0 = entry.0.saturating_add(value);
                } else {
                    entry.1 = entry.1.saturating_add(value);
                }
            }
        }

        Ok(result)
    }
}

pub fn query_process_vram(nvidia_luids: &[(u32, u32)]) -> Result<HashMap<u32, (u64, u64)>, String> {
    let mut reader = PdhVramReader::new()?;
    reader.query(nvidia_luids)
}

fn read_counter_array(counter: PDH_HCOUNTER) -> Result<Vec<(String, u64)>, String> {
    let mut buf_size = 0u32;
    let mut item_count = 0u32;

    // SAFETY: First call queries required buffer byte size with null output pointer.
    let status = unsafe {
        PdhGetFormattedCounterArrayW(
            counter,
            PDH_FMT_LARGE,
            &mut buf_size,
            &mut item_count,
            None,
        )
    };
    if status == ERROR_SUCCESS.0 && item_count == 0 {
        return Ok(Vec::new());
    }
    if status != PDH_MORE_DATA && status != ERROR_SUCCESS.0 {
        return Err(format!("PdhGetFormattedCounterArrayW(size) failed: 0x{status:08x}"));
    }
    if buf_size == 0 {
        return Ok(Vec::new());
    }

    let elem_size = std::mem::size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>();
    let mut cap = (buf_size as usize).div_ceil(elem_size) + 8;

    for _attempt in 0..3 {
        let mut buffer = vec![PDH_FMT_COUNTERVALUE_ITEM_W::default(); cap];
        let mut actual_buf_size = (buffer.len() * elem_size) as u32;
        let mut actual_count = 0u32;

        // SAFETY: buffer is properly aligned for PDH_FMT_COUNTERVALUE_ITEM_W and large enough for actual_buf_size bytes.
        let status2 = unsafe {
            PdhGetFormattedCounterArrayW(
                counter,
                PDH_FMT_LARGE,
                &mut actual_buf_size,
                &mut actual_count,
                Some(buffer.as_mut_ptr()),
            )
        };
        if status2 == PDH_MORE_DATA {
            let needed = (actual_buf_size as usize).div_ceil(elem_size) + 8;
            cap = needed.max(cap.saturating_mul(2));
            continue;
        }
        if status2 != ERROR_SUCCESS.0 {
            return Err(format!("PdhGetFormattedCounterArrayW(data) failed: 0x{status2:08x}"));
        }

        let count = (actual_count as usize).min(buffer.len());
        let mut out = Vec::with_capacity(count);
        for item in &buffer[..count] {
            if item.szName.is_null() {
                continue;
            }
            // SAFETY: PDH writes a valid NUL-terminated UTF-16 string into szName within buffer.
            let name = unsafe { wide_ptr_to_string(item.szName.0) };
            // SAFETY: Counter was queried with PDH_FMT_LARGE, so Anonymous.largeValue is the active union variant.
            let raw_val = unsafe { item.FmtValue.Anonymous.largeValue };
            let val = if raw_val > 0 { raw_val as u64 } else { 0 };
            out.push((name, val));
        }
        let _ = null_mut::<u8>();
        return Ok(out);
    }

    Err("PdhGetFormattedCounterArrayW exceeded retry budget (PDH_MORE_DATA)".to_string())
}

/// # Safety
/// `ptr` must point to a valid NUL-terminated UTF-16 string.
unsafe fn wide_ptr_to_string(ptr: *const u16) -> String {
    let mut len = 0usize;
    // SAFETY: Caller guarantees NUL termination.
    while unsafe { *ptr.add(len) } != 0 {
        len += 1;
    }
    // SAFETY: Slice covers `len` initialized UTF-16 code units before the NUL terminator.
    let slice = unsafe { std::slice::from_raw_parts(ptr, len) };
    String::from_utf16_lossy(slice)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_wddm_gpu_instance() {
        let s = "pid_1988_luid_0x00000000_0x00011a43_phys_0";
        let parsed = parse_pdh_gpu_instance(s).expect("should parse");
        assert_eq!(
            parsed,
            PdhGpuInstance {
                pid: 1988,
                luid_high: 0,
                luid_low: 0x11a43,
                phys_index: 0,
            }
        );
    }

    #[test]
    fn rejects_malformed_gpu_instance() {
        assert!(parse_pdh_gpu_instance("_Total").is_none());
        assert!(parse_pdh_gpu_instance("pid_abc_luid_0x0_0x1_phys_0").is_none());
        assert!(parse_pdh_gpu_instance("pid_12_luid_0x0_0xZZ_phys_0").is_none());
        assert!(parse_pdh_gpu_instance("pid_12_no_luid").is_none());
    }
}
