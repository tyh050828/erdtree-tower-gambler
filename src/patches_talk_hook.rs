//! 帕琪（骰子赌徒 `Draw::Dice`）原生对话菜单扩展钩子：
//! 通过解析 `eldenring.exe` 的 MSVC RTTI 虚表定位 `CSEzStateTalkEvent::invoke` 与
//! `CSEzStateTalkEnv::invoke`（零硬编码 RVA），在赌徒职业打开帕琪对话菜单时动态追加第 3 个按钮
//! 「命运赌桌」（选项 ID = 3，文本 ID = `30_002_000`，通过宿主 `register_fmg_text` 提供）。

use std::ffi::c_void;
use std::mem::{ManuallyDrop, MaybeUninit};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use eldenring::cs::{CSEzStateTalkEnv, CSEzStateTalkEvent};
use eldenring::ez_state::{EzStateEnvironmentQuery, EzStateEvent, EzStateRawValue, EzStateValue};
use minhook::MinHook;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;

pub const FATE_TABLE_OPTION_FMG: i32 = 30_002_000;
pub const FATE_TABLE_CHOICE_ID: i32 = 3;

const EVENT_ADD_TALK_LIST_DATA: i32 = 19;
const EVENT_CLEAR_TALK_LIST: i32 = 20;
const ENV_GET_TALK_LIST_RESULT: i32 = 23;
const PATCHES_DICE_OPTION2_FMG: i32 = 9500131;

const RTTI_TALK_EVENT: &[u8] = b".?AVCSEzStateTalkEvent@CS@@\0";
const RTTI_TALK_ENV: &[u8] = b".?AVCSEzStateTalkEnv@CS@@\0";

static FATE_TABLE_READY: AtomicBool = AtomicBool::new(false);
static PENDING_FATE_TABLE: AtomicBool = AtomicBool::new(false);
static PATCHES_TALK_NPC: AtomicUsize = AtomicUsize::new(0);
static ORIG_EVENT: AtomicUsize = AtomicUsize::new(0);
static ORIG_ENV: AtomicUsize = AtomicUsize::new(0);

type TalkEventInvokeFn = unsafe extern "C" fn(*mut CSEzStateTalkEvent, *const EzStateEvent);
type TalkEnvInvokeFn = unsafe extern "C" fn(
    *mut CSEzStateTalkEnv,
    *mut MaybeUninit<EzStateRawValue>,
    *const EzStateEnvironmentQuery,
) -> *const EzStateRawValue;

pub fn set_fate_table_ready(ready: bool) {
    FATE_TABLE_READY.store(ready, Ordering::Release);
    if !ready {
        PATCHES_TALK_NPC.store(0, Ordering::Release);
    }
}

pub fn take_pending_fate_table() -> bool {
    PENDING_FATE_TABLE.swap(false, Ordering::AcqRel)
}

pub fn clear_pending_fate_table() {
    PENDING_FATE_TABLE.store(false, Ordering::Release);
    PATCHES_TALK_NPC.store(0, Ordering::Release);
}

#[inline]
pub fn is_patches_dice_second_option(event_id: i32, arg0: i32, arg1: i32) -> bool {
    event_id == EVENT_ADD_TALK_LIST_DATA && arg0 == 2 && arg1 == PATCHES_DICE_OPTION2_FMG
}

struct PeSection {
    name: [u8; 8],
    vaddr: usize,
    vsize: usize,
    characteristics: u32,
}

fn pe_sections(base: usize) -> Option<Vec<PeSection>> {
    let dos = unsafe { std::slice::from_raw_parts(base as *const u8, 0x40) };
    if dos[0] != b'M' || dos[1] != b'Z' {
        return None;
    }
    let lfanew = u32::from_le_bytes(dos[0x3c..0x40].try_into().ok()?) as usize;
    if !(0x40..=0x1000).contains(&lfanew) {
        return None;
    }
    let nt = unsafe { std::slice::from_raw_parts((base + lfanew) as *const u8, 0x18) };
    if nt[0..4] != [b'P', b'E', 0, 0] {
        return None;
    }
    let num_sections = u16::from_le_bytes(nt[6..8].try_into().ok()?) as usize;
    let opt_size = u16::from_le_bytes(nt[20..22].try_into().ok()?) as usize;
    let sec_base = base + lfanew + 0x18 + opt_size;
    let raw = unsafe { std::slice::from_raw_parts(sec_base as *const u8, num_sections * 40) };
    let mut out = Vec::with_capacity(num_sections);
    for chunk in raw.chunks_exact(40) {
        let mut name = [0u8; 8];
        name.copy_from_slice(&chunk[0..8]);
        let vsize = u32::from_le_bytes(chunk[8..12].try_into().ok()?) as usize;
        let vaddr = u32::from_le_bytes(chunk[12..16].try_into().ok()?) as usize;
        let characteristics = u32::from_le_bytes(chunk[36..40].try_into().ok()?) as u32;
        if vsize > 0 {
            out.push(PeSection {
                name,
                vaddr,
                vsize,
                characteristics,
            });
        }
    }
    Some(out)
}

fn is_exec_addr(base: usize, sections: &[PeSection], addr: usize) -> bool {
    sections.iter().any(|s| {
        if (s.characteristics & 0x2000_0000) == 0 {
            return false;
        }
        let start = base + s.vaddr;
        let end = start.saturating_add(s.vsize);
        addr >= start && addr < end
    })
}

fn find_bytes_in_section(base: usize, sec: &PeSection, pat: &[u8]) -> Option<usize> {
    if pat.is_empty() || sec.vsize < pat.len() {
        return None;
    }
    let slice = unsafe { std::slice::from_raw_parts((base + sec.vaddr) as *const u8, sec.vsize) };
    let mut found: Option<usize> = None;
    for (idx, win) in slice.windows(pat.len()).enumerate() {
        if win == pat {
            if found.is_some() {
                return None;
            }
            found = Some(base + sec.vaddr + idx);
        }
    }
    found
}

fn col_header_pattern(td_rva: u32) -> [u8; 16] {
    let mut pat = [0u8; 16];
    pat[0..4].copy_from_slice(&1u32.to_le_bytes());
    pat[4..8].copy_from_slice(&0u32.to_le_bytes());
    pat[8..12].copy_from_slice(&0u32.to_le_bytes());
    pat[12..16].copy_from_slice(&td_rva.to_le_bytes());
    pat
}

fn resolve_rtti_vft_slot1(base: usize, sections: &[PeSection], rtti_name: &[u8]) -> Option<usize> {
    let td_name_addr = sections
        .iter()
        .filter(|s| s.name.starts_with(b".data\0") || s.name.starts_with(b".rdata\0"))
        .find_map(|s| find_bytes_in_section(base, s, rtti_name))?;
    let td_rva = u32::try_from(td_name_addr.checked_sub(base)?.checked_sub(0x10)?).ok()?;
    let col_pat = col_header_pattern(td_rva);

    let rdata_secs: Vec<&PeSection> = sections
        .iter()
        .filter(|s| s.name.starts_with(b".rdata\0"))
        .collect();

    let mut col_rva: Option<u32> = None;
    for sec in &rdata_secs {
        if sec.vsize < 0x18 {
            continue;
        }
        let slice = unsafe { std::slice::from_raw_parts((base + sec.vaddr) as *const u8, sec.vsize) };
        for (idx, win) in slice.windows(col_pat.len()).enumerate() {
            if win != col_pat || idx + 0x18 > sec.vsize {
                continue;
            }
            let candidate_rva = u32::try_from(sec.vaddr + idx).ok()?;
            let self_rva = u32::from_le_bytes(slice[idx + 0x14..idx + 0x18].try_into().ok()?);
            if self_rva == candidate_rva {
                if col_rva.is_some() {
                    return None;
                }
                col_rva = Some(candidate_rva);
            }
        }
    }

    let col_va = (base + col_rva? as usize) as u64;
    let col_va_bytes = col_va.to_le_bytes();
    let mut vft_slot1: Option<usize> = None;
    for sec in &rdata_secs {
        if sec.vsize < 24 {
            continue;
        }
        let slice = unsafe { std::slice::from_raw_parts((base + sec.vaddr) as *const u8, sec.vsize) };
        for (idx, win) in slice.windows(8).enumerate() {
            if win != col_va_bytes || idx + 24 > sec.vsize {
                continue;
            }
            let fn0 = usize::from_le_bytes(slice[idx + 8..idx + 16].try_into().ok()?);
            let fn1 = usize::from_le_bytes(slice[idx + 16..idx + 24].try_into().ok()?);
            if is_exec_addr(base, sections, fn0) && is_exec_addr(base, sections, fn1) {
                if vft_slot1.is_some() {
                    return None;
                }
                vft_slot1 = Some(fn1);
            }
        }
    }
    vft_slot1
}

unsafe extern "C" fn detour_talk_event(this: *mut CSEzStateTalkEvent, ev: *const EzStateEvent) {
    let orig_addr = ORIG_EVENT.load(Ordering::Acquire);
    if orig_addr == 0 {
        return;
    }
    let orig: TalkEventInvokeFn = unsafe { std::mem::transmute(orig_addr) };
    unsafe { orig(this, ev) };

    let _ = catch_unwind(AssertUnwindSafe(|| {
        let Some(this_ref) = (unsafe { this.as_ref() }) else {
            return;
        };
        let Some(ev_ref) = (unsafe { ev.as_ref() }) else {
            return;
        };
        let npc = this_ref.npc_talk_ins.as_ptr() as usize;
        let id = ev_ref.id();
        if id == EVENT_CLEAR_TALK_LIST {
            if PATCHES_TALK_NPC.load(Ordering::Acquire) == npc {
                PATCHES_TALK_NPC.store(0, Ordering::Release);
            }
            return;
        }
        if !FATE_TABLE_READY.load(Ordering::Acquire) {
            return;
        }
        let args = ev_ref.args.as_slice();
        if args.len() != 3 {
            return;
        }
        let arg0 = i32::from(EzStateValue::from(&args[0]));
        let arg1 = i32::from(EzStateValue::from(&args[1]));
        if is_patches_dice_second_option(id, arg0, arg1) {
            let mut extra = ManuallyDrop::new(unsafe { std::ptr::read(ev) });
            let slice = extra.args.as_mut_slice();
            slice[0] = EzStateValue::Int32(FATE_TABLE_CHOICE_ID).into();
            slice[1] = EzStateValue::Int32(FATE_TABLE_OPTION_FMG).into();
            slice[2] = EzStateValue::Int32(-1).into();
            unsafe { orig(this, &*extra) };
            PATCHES_TALK_NPC.store(npc, Ordering::Release);
        }
    }));
}

unsafe extern "C" fn detour_talk_env(
    this: *mut CSEzStateTalkEnv,
    result: *mut MaybeUninit<EzStateRawValue>,
    query: *const EzStateEnvironmentQuery,
) -> *const EzStateRawValue {
    let orig_addr = ORIG_ENV.load(Ordering::Acquire);
    if orig_addr == 0 {
        return result.cast();
    }
    let orig: TalkEnvInvokeFn = unsafe { std::mem::transmute(orig_addr) };
    let ret = unsafe { orig(this, result, query) };

    let _ = catch_unwind(AssertUnwindSafe(|| {
        let Some(this_ref) = (unsafe { this.as_ref() }) else {
            return;
        };
        let Some(query_ref) = (unsafe { query.as_ref() }) else {
            return;
        };
        if query_ref.id() != ENV_GET_TALK_LIST_RESULT {
            return;
        }
        let npc = this_ref.npc_talk_ins.as_ptr() as usize;
        if PATCHES_TALK_NPC.load(Ordering::Acquire) != npc {
            return;
        }
        let Some(raw) = (unsafe { ret.as_ref() }) else {
            return;
        };
        let chosen = i32::from(EzStateValue::from(raw));
        if chosen != 0 {
            PATCHES_TALK_NPC.store(0, Ordering::Release);
            if chosen == FATE_TABLE_CHOICE_ID {
                FATE_TABLE_READY.store(false, Ordering::Release);
                PENDING_FATE_TABLE.store(true, Ordering::Release);
            }
        }
    }));

    ret
}

pub unsafe fn install() -> Result<(), String> {
    let base = unsafe { GetModuleHandleW(None) }
        .map(|h| h.0 as usize)
        .unwrap_or(0);
    if base == 0 {
        return Err("游戏主模块句柄获取失败".into());
    }
    let sections = pe_sections(base).ok_or_else(|| "PE 节表解析失败".to_string())?;
    let talk_event_fn = resolve_rtti_vft_slot1(base, &sections, RTTI_TALK_EVENT)
        .ok_or_else(|| "未找到 CSEzStateTalkEvent::invoke".to_string())?;
    let talk_env_fn = resolve_rtti_vft_slot1(base, &sections, RTTI_TALK_ENV)
        .ok_or_else(|| "未找到 CSEzStateTalkEnv::invoke".to_string())?;

    let orig_ev = unsafe { MinHook::create_hook(talk_event_fn as *mut c_void, detour_talk_event as *mut c_void) }
        .map_err(|e| format!("TalkEvent hook 失败: {e:?}"))?;
    ORIG_EVENT.store(orig_ev as usize, Ordering::Release);
    if let Err(e) = unsafe { MinHook::enable_hook(talk_event_fn as *mut c_void) } {
        ORIG_EVENT.store(0, Ordering::Release);
        return Err(format!("启用 TalkEvent hook 失败: {e:?}"));
    }

    let orig_env = match unsafe {
        MinHook::create_hook(talk_env_fn as *mut c_void, detour_talk_env as *mut c_void)
    } {
        Ok(addr) => addr,
        Err(e) => {
            let _ = unsafe { MinHook::disable_hook(talk_event_fn as *mut c_void) };
            ORIG_EVENT.store(0, Ordering::Release);
            return Err(format!("TalkEnv hook 失败: {e:?}"));
        }
    };
    ORIG_ENV.store(orig_env as usize, Ordering::Release);
    if let Err(e) = unsafe { MinHook::enable_hook(talk_env_fn as *mut c_void) } {
        let _ = unsafe { MinHook::disable_hook(talk_event_fn as *mut c_void) };
        ORIG_EVENT.store(0, Ordering::Release);
        ORIG_ENV.store(0, Ordering::Release);
        return Err(format!("启用 TalkEnv hook 失败: {e:?}"));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_only_patches_second_dice_option() {
        assert!(is_patches_dice_second_option(19, 2, 9500131));
        assert!(!is_patches_dice_second_option(19, 1, 9500130));
        assert!(!is_patches_dice_second_option(19, 2, 9500133));
        assert!(!is_patches_dice_second_option(20, 2, 9500131));
    }

    #[test]
    fn col_header_encodes_msvc_x64_signature_and_td_rva() {
        let pat = col_header_pattern(0x03d1_2918);
        assert_eq!(&pat[0..4], &1u32.to_le_bytes());
        assert_eq!(&pat[4..12], &[0u8; 8]);
        assert_eq!(&pat[12..16], &0x03d1_2918u32.to_le_bytes());
    }
}
