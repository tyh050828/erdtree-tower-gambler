//! 黄金树爬塔（Erdtree Tower）独立玩法扩展插件（Demo）：赌徒职业（Gambler）。
//! 基于 Erdtree Tower Plugin SDK v1 (`erdtree_tower_api_v1.h`)，`scope = TOWER_SCOPE_GAMEPLAY`。
//! 兼容黄金树爬塔 2.6.0+ 与艾尔登法环本体 2.6.x / 2.7.0 / 2.7.1 / 2.7.2.0（零硬编码 RVA，特征码扫描叠加挂钩）。

mod damage_hook;
mod debug_panel;
mod hud;
mod patches_talk_hook;
mod starting_ash;

use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU8, AtomicU16, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use eldenring::cs::{
    CSFeManHudState, CSFeManImp, FieldInsHandle, ItemCategory, ItemId, WorldChrMan,
};
use fromsoftware_shared::FromStatic;

use hud::GamblerHudState;

const API_VERSION: u32 = 1;
const SCOPE_GAMEPLAY: u32 = 1;
const TOWER_OK: i32 = 0;
const TOWER_ERR_INVALID_ARG: i32 = -1;

// 基础职业索引（Class::PLAYABLE 中 0 = 守誓骑士，与调香师 2 = 影刃 隔离余烬池）
const BASE_CLASS_VAGABOND: u8 = 0;

// 赌徒开局装备：庆典小镰刀 + 小圆盾 + 黑布风帽 & 帕奇同款皮革三件套
const GAMBLER_SICKLE_RAW: i32 = 1_060_000;
const GAMBLER_BUCKLER_RAW: i32 = 30_000_000;
const GAMBLER_HOOD_RAW: u32 = 1_400_000;
const GAMBLER_EXTRA_ARMOR_IDS: [u32; 3] = [1_400_100, 1_400_200, 1_400_300];
const GAMBLER_TALISMAN: u32 = 1110;
const GAMBLER_STAT: u32 = 12;
const GAMBLER_LEVEL: u32 = 17;
const GAMBLER_START_RUNES: u32 = 500;

// 原版宿主 items::give 单批限制 <= 2 项；小圆盾与皮革三件套在 on_tick 逐件补发
static STARTING_ITEMS: [[i32; 3]; 2] = [
    [GAMBLER_SICKLE_RAW, 1, -1],
    [(0x1000_0000 | GAMBLER_HOOD_RAW) as i32, 1, -1],
];

const ID_EMBER_DOUBLE_COIN: &str = "tyh050828.gambler:double_coin";
const ID_EMBER_HOUSE_CUT: &str = "tyh050828.gambler:house_cut";
const ID_EMBER_LOADED_DICE: &str = "tyh050828.gambler:loaded_dice";
const ID_EMBER_ALL_IN: &str = "tyh050828.gambler:all_in";
const ID_EMBER_SHARP_EDGES: &str = "tyh050828.gambler:sharp_edges";
const ID_EMBER_HIGH_ROLLER: &str = "tyh050828.gambler:high_roller";
const ID_EMBER_GOLDEN_LEDGER: &str = "tyh050828.gambler:golden_ledger";

const ALL_EMBER_IDS: [&str; 7] = [
    ID_EMBER_DOUBLE_COIN,
    ID_EMBER_HOUSE_CUT,
    ID_EMBER_LOADED_DICE,
    ID_EMBER_ALL_IN,
    ID_EMBER_SHARP_EDGES,
    ID_EMBER_HIGH_ROLLER,
    ID_EMBER_GOLDEN_LEDGER,
];

const ID_EVENT_FATE_TABLE: &str = "tyh050828.gambler:fate_table";
const KEY_GAMBLER_SEED: &str = "tyh050828.gambler:seed";
const KEY_STATS_SEED: &str = "tyh050828.gambler:stats_seed";
const KEY_KIT_SEED: &str = "tyh050828.gambler:kit_seed";
const KEY_ALL_IN_WIPED: &str = "tyh050828.gambler:all_in_wiped";
const KEY_EARNED_SEED: &str = "tyh050828.gambler:earned_seed";
const KEY_EARNED_RUNES: &str = "tyh050828.gambler:earned_runes";
const KEY_LAST_EVENT_NODE: &str = "tyh050828.gambler:last_ev_node";
const KEY_PATCHES_FATE_NODE: &str = "tyh050828.gambler:patches_node";
const KEY_ASH_SEED: &str = "tyh050828.gambler:ash_seed";

const BIT_DOUBLE_COIN: u32 = 1 << 0;
const BIT_HOUSE_CUT: u32 = 1 << 1;
const BIT_LOADED_DICE: u32 = 1 << 2;
const BIT_ALL_IN: u32 = 1 << 3;
const BIT_SHARP_EDGES: u32 = 1 << 4;
const BIT_HIGH_ROLLER: u32 = 1 << 5;
const BIT_GOLDEN_LEDGER: u32 = 1 << 6;

const LEDGER_HIT_COOLDOWN_MS: u64 = 1_000;
const MAX_SINGLE_TICK_EARNED_TRACK: u64 = 50_000;

const GAMBLER_ART_RGBA: &[u8] = include_bytes!("../assets/gambler-art.rgba");
const EMBER_ICON_DOUBLE_COIN: &[u8] = include_bytes!("../assets/ember_990051.rgba");
const EMBER_ICON_HOUSE_CUT: &[u8] = include_bytes!("../assets/ember_990052.rgba");
const EMBER_ICON_LOADED_DICE: &[u8] = include_bytes!("../assets/ember_990053.rgba");
const EMBER_ICON_ALL_IN: &[u8] = include_bytes!("../assets/ember_990054.rgba");

const DEBOUNCE_MS: u64 = 80;
const BET_COOLDOWN_MS: u64 = 350;
const HIT_RUNE_COOLDOWN_MS: u64 = 500;
const CRIT_CHARGE_LATCH_MS: u64 = 1000;
const R2_CHARGE_HOLD_MS: u64 = 350;
const HEAVY_CHARGE_SPEFFECT: i32 = 100280;

const TOWER_CLASS_REPLACE_KIT: u32 = 1;
const TOWER_CLASS_DISABLE_BASE_PASSIVE: u32 = 2;
const ID_GAMBLER_CLASS: &str = "tyh050828.gambler:gambler";

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct TowerClassRulesV1 {
    pub flags: u32,
    pub weapons: [u32; 6],
    pub ammo: [u32; 4],
    pub ammo_count: [u32; 4],
    pub armor: [u32; 4],
    pub spells: [u32; 2],
}

fn gambler_class_rules() -> TowerClassRulesV1 {
    TowerClassRulesV1 {
        flags: TOWER_CLASS_REPLACE_KIT | TOWER_CLASS_DISABLE_BASE_PASSIVE,
        weapons: [GAMBLER_BUCKLER_RAW as u32, GAMBLER_SICKLE_RAW as u32, 0, 0, 0, 0],
        ammo: [0; 4],
        ammo_count: [0; 4],
        armor: [
            GAMBLER_HOOD_RAW,
            GAMBLER_EXTRA_ARMOR_IDS[0],
            GAMBLER_EXTRA_ARMOR_IDS[1],
            GAMBLER_EXTRA_ARMOR_IDS[2],
        ],
        spells: [0; 2],
    }
}

#[repr(C)]
pub struct TowerModDesc {
    pub id: *const c_char,
    pub version: *const c_char,
    pub name: *const c_char,
    pub author: *const c_char,
    pub scope: u32,
}

#[repr(C)]
pub struct TowerEmberDef {
    pub id: *const c_char,
    pub name: *const c_char,
    pub effect: *const c_char,
    pub quality: u8,
    pub class_mask: u8,
    pub weight: u16,
}

#[repr(C)]
pub struct TowerClassDef {
    pub id: *const c_char,
    pub name: *const c_char,
    pub role: *const c_char,
    pub passive_name: *const c_char,
    pub passive_desc: *const c_char,
    pub base_class_index: u8,
    pub starting_talisman: u32,
    pub starting_items: *const [i32; 3],
    pub starting_item_count: u32,
}

#[repr(C)]
pub struct TowerBossAffixDef {
    pub id: *const c_char,
    pub title: *const c_char,
    pub desc: *const c_char,
    pub weight: u16,
    pub hp_rate: f32,
    pub atk_rate: f32,
    pub damage_cut_rate: f32,
}

#[repr(C)]
pub struct TowerEventDef {
    pub id: *const c_char,
    pub title: *const c_char,
    pub desc: *const c_char,
    pub weight: u16,
    pub min_act: u8,
}

#[repr(C)]
pub struct TowerShopItemDef {
    pub id: *const c_char,
    pub item_kind: u8,
    pub item_id: i32,
    pub price: i32,
    pub quantity: i16,
    pub weight: u16,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct TowerRunSnapshot {
    pub active: u8,
    pub in_combat: u8,
    pub act: u8,
    pub base_class_index: u8,
    pub node_id: u32,
    pub seed: u64,
    pub player_hp: i32,
    pub player_max_hp: i32,
    pub player_fp: i32,
    pub player_max_fp: i32,
}

#[repr(C)]
pub struct TowerTickContext {
    pub snapshot: TowerRunSnapshot,
    pub uptime_ms: u64,
}

#[repr(C)]
pub struct TowerRunContext {
    pub snapshot: TowerRunSnapshot,
}

#[repr(C)]
pub struct TowerRoomContext {
    pub snapshot: TowerRunSnapshot,
    pub room_kind: u8,
    pub cleared: u8,
    pub custom_event_id: *const c_char,
}

#[repr(C)]
pub struct TowerHitContext {
    pub target_is_player: u8,
    pub attacker_is_player: u8,
    pub damage: i32,
    pub hp_before: i32,
}

#[repr(C)]
pub struct TowerHooksV1 {
    pub on_tick: Option<extern "C" fn(*const TowerTickContext)>,
    pub on_run_start: Option<extern "C" fn(*const TowerRunContext)>,
    pub on_room_enter: Option<extern "C" fn(*const TowerRoomContext)>,
    pub on_room_clear: Option<extern "C" fn(*const TowerRoomContext)>,
    pub on_damage_hit: Option<extern "C" fn(*const TowerHitContext)>,
    pub on_player_dodge: Option<extern "C" fn(*const TowerTickContext)>,
}

#[repr(C)]
pub struct TowerPluginApiV1 {
    pub api_version: u32,
    pub struct_size: u32,
    pub register_mod: extern "C" fn(*const TowerModDesc) -> i32,
    pub log_message: extern "C" fn(i32, *const c_char),
    pub register_ember: extern "C" fn(i32, *const TowerEmberDef) -> i32,
    pub register_class: extern "C" fn(i32, *const TowerClassDef) -> i32,
    pub register_boss_affix: extern "C" fn(i32, *const TowerBossAffixDef) -> i32,
    pub register_event: extern "C" fn(i32, *const TowerEventDef) -> i32,
    pub register_shop_item: extern "C" fn(i32, *const TowerShopItemDef) -> i32,
    pub register_hooks: extern "C" fn(i32, *const TowerHooksV1) -> i32,
    pub give_item: extern "C" fn(i32, i32, i32) -> i32,
    pub apply_player_speffect: extern "C" fn(i32) -> i32,
    pub remove_player_speffect: extern "C" fn(i32) -> i32,
    pub show_notice: extern "C" fn(*const c_char, u32) -> i32,
    pub has_custom_ember: extern "C" fn(*const c_char) -> i32,
    pub grant_custom_ember: extern "C" fn(*const c_char) -> i32,
    pub get_custom_state: extern "C" fn(*const c_char, *mut c_char, u32) -> i32,
    pub set_custom_state: extern "C" fn(*const c_char, *const c_char) -> i32,
    pub query_run_snapshot: extern "C" fn(*mut TowerRunSnapshot) -> i32,
    pub register_fmg_text: extern "C" fn(i32, *const c_char) -> i32,
    pub register_image: Option<extern "C" fn(i32, *const c_char, *const u8, u32, u32) -> i32>,
    pub set_ember_icon: Option<extern "C" fn(i32, *const c_char, *const c_char) -> i32>,
    pub set_class_art: Option<extern "C" fn(i32, *const c_char, *const c_char) -> i32>,
    pub set_class_rules: Option<extern "C" fn(i32, *const c_char, *const TowerClassRulesV1) -> i32>,
    pub register_class_hooks: Option<extern "C" fn(i32, *const c_char, *const TowerHooksV1) -> i32>,
    pub get_custom_class_id: Option<extern "C" fn(*mut c_char, u32) -> i32>,
}

static HOST_API: AtomicUsize = AtomicUsize::new(0);
static MOD_HANDLE: AtomicI32 = AtomicI32::new(-1);
static HOOK_INSTALLED: AtomicBool = AtomicBool::new(false);
static TALK_HOOK_INSTALLED: AtomicBool = AtomicBool::new(false);
static HAS_CLASS_RULES: AtomicBool = AtomicBool::new(false);
static DEBUG_FORCED_FACE: AtomicU8 = AtomicU8::new(0);

fn active_custom_class_id() -> Option<String> {
    if !HAS_CLASS_RULES.load(Ordering::Acquire) {
        return None;
    }
    let api = api_ref()?;
    let getter = api.get_custom_class_id?;
    let mut buf = [0u8; 96];
    let rc = getter(buf.as_mut_ptr() as *mut c_char, buf.len() as u32);
    if rc <= 0 {
        return None;
    }
    let len = (rc as usize).min(buf.len() - 1);
    std::str::from_utf8(&buf[..len]).ok().map(str::to_owned)
}

// 战斗钩子快路径原子快照（禁止在伤害回调里拿重锁或读写游戏世界对象）
static RNG_STATE: AtomicU64 = AtomicU64::new(0);
static ACTIVE: AtomicBool = AtomicBool::new(false);
static OWNER_BITS: AtomicU64 = AtomicU64::new(0);
static OWNER_ADDR: AtomicUsize = AtomicUsize::new(0);
static HELD_RUNES: AtomicU32 = AtomicU32::new(0);
static EARNED_RUNES: AtomicU64 = AtomicU64::new(0);
static EMBER_FLAGS: AtomicU32 = AtomicU32::new(0);
static IN_COMBAT: AtomicBool = AtomicBool::new(false);
static IN_BOSS: AtomicBool = AtomicBool::new(false);
static UPTIME_MS: AtomicU64 = AtomicU64::new(0);

static CRIT_OR_CHARGE_UNTIL_MS: AtomicU64 = AtomicU64::new(0);
static R2_HOLD_SINCE_MS: AtomicU64 = AtomicU64::new(0);
static COIN_LETHAL_USED: AtomicBool = AtomicBool::new(false);
static PITY_STREAK: AtomicU8 = AtomicU8::new(0);
static LAST_ROLL_AT_MS: AtomicU64 = AtomicU64::new(0);
static LAST_BET_AT_MS: AtomicU64 = AtomicU64::new(0);
static LAST_LEDGER_HIT_MS: AtomicU64 = AtomicU64::new(0);
static LAST_ROLL_FACE: AtomicU8 = AtomicU8::new(0);
static LAST_ROLL_MULT_BPS: AtomicU32 = AtomicU32::new(100);

// 由伤害回调入队、在主线程 on_tick 中安全落盘到 PlayerGameData / ChrIns 的增量
static PENDING_RUNES_ADD: AtomicU32 = AtomicU32::new(0);
static PENDING_STAMINA_ADD: AtomicI32 = AtomicI32::new(0);
static PENDING_EVENT_RUNES_DELTA: AtomicI32 = AtomicI32::new(0);
static PENDING_PCT_CUT_BPS: AtomicU16 = AtomicU16::new(0);
static PENDING_STAKES: OnceLock<Mutex<Vec<(i32, u8)>>> = OnceLock::new();
static HIT_RUNE_COOLDOWNS: OnceLock<Mutex<HashMap<u64, u64>>> = OnceLock::new();
static RUNTIME: OnceLock<Mutex<RuntimeState>> = OnceLock::new();

#[derive(Default)]
struct RuntimeState {
    active_seed: Option<u64>,
    not_gambler_seed: Option<u64>,
    stats_applied_seed: Option<u64>,
    kit_granted_seed: Option<u64>,
    all_in_wiped_seed: Option<u64>,
    last_room_kind: u8,
    last_node_key: Option<(u64, u8, u32)>,
    last_observed_runes: Option<(u64, u32)>,
    total_earned_runes: u64,
    persisted_earned_runes: u64,
    last_event_node: Option<String>,
    last_patches_fate_node: Option<String>,
    ash_granted_seed: Option<u64>,
    pending_ash_swap: Option<starting_ash::PendingAshSwap>,
}

impl RuntimeState {
    fn reset_for_new_run(&mut self) {
        *self = Self::default();
    }

    fn handle_run_start(&mut self, seed: u64, act: u8, has_persisted_run_state: bool) -> bool {
        let same_run = act > 1 || has_persisted_run_state;
        if same_run {
            let rebind = |slot: &mut Option<u64>| {
                if slot.is_some() {
                    *slot = Some(seed);
                }
            };
            rebind(&mut self.active_seed);
            rebind(&mut self.not_gambler_seed);
            rebind(&mut self.stats_applied_seed);
            rebind(&mut self.kit_granted_seed);
            rebind(&mut self.ash_granted_seed);
            rebind(&mut self.all_in_wiped_seed);
            if let Some((_, prev_runes)) = self.last_observed_runes {
                self.last_observed_runes = Some((seed, prev_runes));
            }
            self.last_room_kind = 0;
            self.last_node_key = None;
            true
        } else {
            self.reset_for_new_run();
            false
        }
    }
}

fn is_run_flag_set(in_mem_seed: Option<u64>, seed: u64, persisted_flag: bool) -> bool {
    in_mem_seed == Some(seed) || persisted_flag
}

fn is_initial_setup_done(in_mem_seed: Option<u64>, seed: u64, persisted_flag: bool, act: u8) -> bool {
    in_mem_seed == Some(seed) || persisted_flag || act > 1
}

fn runtime_state() -> &'static Mutex<RuntimeState> {
    RUNTIME.get_or_init(|| Mutex::new(RuntimeState::default()))
}

fn pending_stakes() -> &'static Mutex<Vec<(i32, u8)>> {
    PENDING_STAKES.get_or_init(|| Mutex::new(Vec::new()))
}

fn hit_cooldowns() -> &'static Mutex<HashMap<u64, u64>> {
    HIT_RUNE_COOLDOWNS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn api_ref() -> Option<&'static TowerPluginApiV1> {
    let ptr = HOST_API.load(Ordering::Acquire) as *const TowerPluginApiV1;
    unsafe { ptr.as_ref() }
}

pub(crate) fn emit_log(msg: impl Into<String>) {
    let Some(api) = api_ref() else { return };
    let handle = MOD_HANDLE.load(Ordering::Acquire);
    if handle >= 0
        && let Ok(c) = CString::new(msg.into())
    {
        (api.log_message)(handle, c.as_ptr());
    }
}

fn show_notice(msg: &str, duration_ms: u32) {
    let Some(api) = api_ref() else { return };
    if let Ok(c) = CString::new(msg) {
        let _ = (api.show_notice)(c.as_ptr(), duration_ms);
    }
}

fn give_item(item_id: i32, quantity: i32, ash_of_war: i32) {
    let Some(api) = api_ref() else { return };
    let _ = (api.give_item)(item_id, quantity, ash_of_war);
}

fn has_ember(id: &str) -> bool {
    let Some(api) = api_ref() else { return false };
    let Ok(c) = CString::new(id) else {
        return false;
    };
    (api.has_custom_ember)(c.as_ptr()) == 1
}

fn grant_ember(id: &str) {
    let Some(api) = api_ref() else { return };
    if let Ok(c) = CString::new(id) {
        let _ = (api.grant_custom_ember)(c.as_ptr());
    }
}

fn has_state_flag(key: &str) -> bool {
    get_state_string(key).is_some_and(|v| !v.is_empty())
}

fn get_state_u64(key: &str) -> Option<u64> {
    get_state_string(key)?.trim().parse::<u64>().ok()
}

fn get_state_string(key: &str) -> Option<String> {
    let api = api_ref()?;
    let ckey = CString::new(key).ok()?;
    let mut buf = [0u8; 64];
    let rc = (api.get_custom_state)(ckey.as_ptr(), buf.as_mut_ptr() as *mut c_char, buf.len() as u32);
    if rc <= 0 {
        return None;
    }
    let len = (rc as usize).min(buf.len() - 1);
    std::str::from_utf8(&buf[..len]).ok().map(|s| s.trim().to_owned())
}

fn set_state_u64(key: &str, val: u64) {
    set_state_string(key, &val.to_string());
}

fn set_state_string(key: &str, val: &str) {
    let Some(api) = api_ref() else { return };
    if let (Ok(k), Ok(v)) = (CString::new(key), CString::new(val)) {
        let _ = (api.set_custom_state)(k.as_ptr(), v.as_ptr());
    }
}

pub fn event_node_key(seed: u64, act: u8, node_id: u32) -> String {
    format!("{seed}:{act}:{node_id}")
}

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

fn next_rand() -> u64 {
    let mut cur = RNG_STATE.load(Ordering::Relaxed);
    if cur == 0 {
        let seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0x5eed_cafe_1234_5678, |d| d.as_nanos() as u64)
            ^ UPTIME_MS.load(Ordering::Relaxed).wrapping_add(1);
        let _ = RNG_STATE.compare_exchange(0, seed.max(1), Ordering::Relaxed, Ordering::Relaxed);
        cur = RNG_STATE.load(Ordering::Relaxed);
    }
    loop {
        let next = splitmix64(cur);
        match RNG_STATE.compare_exchange_weak(cur, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return next,
            Err(observed) => cur = observed,
        }
    }
}

/// 筹码增伤百分比：每携带 4,000 卢恩 +2%，上限 +20%（40,000 卢恩封顶）
pub fn chip_bonus_percent(held_runes: u32) -> u32 {
    (held_runes / 4_000).min(10) * 2
}

/// 命中爆卢恩数值：按最终伤害约 12%，下限 15、上限 600
pub fn hit_rune_gain(final_damage: i32) -> u32 {
    if final_damage <= 0 {
        return 0;
    }
    ((i64::from(final_damage) * 12) / 100).clamp(15, 600) as u32
}

/// 庄家抽水（6 点大成功）：额外掉落本次伤害约 20% 卢恩（上限 1,000）
pub fn house_cut_rune_gain(final_damage: i32) -> u32 {
    if final_damage <= 0 {
        return 0;
    }
    ((i64::from(final_damage) * 20) / 100).clamp(1, 1_000) as u32
}

/// 黄金账簿命中额外获取卢恩：按最终伤害平方根边际递减，下限 10、上限 220（1s CD）
pub fn golden_ledger_hit_runes(final_damage: i32) -> u32 {
    if final_damage <= 0 {
        return 0;
    }
    ((f64::from(final_damage).sqrt() * 4.5).round() as u32).clamp(10, 220)
}

/// 黄金账簿累计获利增伤百分比：分段边际递减，180,000 累计卢恩封顶 +25%
pub fn golden_ledger_bonus_percent(earned_runes: u64) -> u32 {
    let t1 = (earned_runes.min(20_000) / 2_000) as u32;
    let t2 = (earned_runes.saturating_sub(20_000).min(60_000) / 6_000) as u32;
    let t3 = (earned_runes.saturating_sub(80_000).min(100_000) / 20_000) as u32;
    t1 + t2 + t3
}

/// 是否允许结算战斗卢恩/赌局奖惩（仅正式战斗房间生效，防止营地假人刷钱或扣钱）
pub fn should_settle_combat_runes(in_combat: bool) -> bool {
    in_combat
}

/// 命运骰子赌局奖惩：(卢恩变化量, 缺钱时按最大生命百分比扣除；上三点与下三点金额对称)
pub fn dice_stake_for_face(face: u8) -> (i32, u8) {
    match face {
        1 => (-200, 5),
        2 => (-120, 3),
        3 => (-60, 2),
        4 => (60, 0),
        5 => (120, 0),
        _ => (200, 0),
    }
}

/// 结算单次赌局奖惩：下三点优先扣卢恩，缺口按比例扣除最大生命（必保底留 1 HP）；上三点奖励卢恩
pub fn settle_dice_stake(
    held_runes: u32,
    max_hp: i32,
    cur_hp: i32,
    rune_delta: i32,
    fallback_hp_pct: u8,
) -> (u32, i32) {
    if rune_delta >= 0 {
        return (
            held_runes.saturating_add(rune_delta as u32).min(999_999_999),
            cur_hp,
        );
    }
    let cost = rune_delta.unsigned_abs();
    let paid = held_runes.min(cost);
    let shortfall = cost - paid;
    let new_runes = held_runes - paid;
    let new_hp = if shortfall > 0 && fallback_hp_pct > 0 && max_hp > 0 && cur_hp > 1 {
        let hp_loss = ((i64::from(max_hp) * i64::from(fallback_hp_pct) * i64::from(shortfall))
            / (100 * i64::from(cost)))
        .max(1) as i32;
        cur_hp.saturating_sub(hp_loss).max(1)
    } else {
        cur_hp
    };
    (new_runes, new_hp)
}

#[derive(Clone, Copy, Debug)]
struct DiceConfig {
    loaded_dice: bool,
    all_in: bool,
    house_cut: bool,
    sharp_edges: bool,
    high_roller: bool,
    golden_ledger: bool,
    held_runes: u32,
    earned_runes: u64,
    in_boss: bool,
}

impl DiceConfig {
    fn from_flags(flags: u32, held_runes: u32, earned_runes: u64, in_boss: bool) -> Self {
        Self {
            loaded_dice: (flags & BIT_LOADED_DICE) != 0,
            all_in: (flags & BIT_ALL_IN) != 0,
            house_cut: (flags & BIT_HOUSE_CUT) != 0,
            sharp_edges: (flags & BIT_SHARP_EDGES) != 0,
            high_roller: (flags & BIT_HIGH_ROLLER) != 0,
            golden_ledger: (flags & BIT_GOLDEN_LEDGER) != 0,
            held_runes,
            earned_runes,
            in_boss,
        }
    }

    fn pity_threshold(self) -> u8 {
        if self.sharp_edges { 7 } else { 10 }
    }

    fn floor_bps(self) -> u16 {
        if self.sharp_edges { 40 } else { 0 }
    }

    fn hit_rune_chance(self) -> u8 {
        if self.high_roller { 35 } else { 25 }
    }
}

fn roll_dice_face(roll_u64: u64, streak: u8, cfg: DiceConfig, forced_jackpot: bool) -> (u8, u8) {
    if forced_jackpot {
        return (6, 0);
    }
    let threshold = cfg.pity_threshold().max(1);
    if streak + 1 >= threshold {
        return (6, 0);
    }
    let extra_jackpot_pct = if streak >= 4 {
        u32::from(streak - 3).saturating_mul(15).min(100)
    } else {
        0
    };
    let face = if extra_jackpot_pct > 0 && (roll_u64 % 100) < u64::from(extra_jackpot_pct) {
        6
    } else if cfg.loaded_dice {
        let r = (roll_u64 >> 8) % 6;
        if r == 0 {
            2 + ((roll_u64 >> 16) % 4) as u8
        } else {
            (r + 1) as u8
        }
    } else {
        ((roll_u64 % 6) + 1) as u8
    };
    if face == 6 {
        (6, 0)
    } else {
        (face, streak.saturating_add(1))
    }
}

fn dice_multiplier_bps(face: u8, cfg: DiceConfig) -> u32 {
    let mut bps = match face {
        1 => u32::from(cfg.floor_bps()),
        2 => 50,
        3 => 85,
        4 => 110,
        5 => 135,
        _ => 165,
    };
    if cfg.all_in {
        if face == 6 {
            bps = 200;
        } else {
            bps = bps.max(100);
        }
    }
    if face == 6 {
        if cfg.house_cut && cfg.held_runes >= 30_000 {
            bps += 25;
        }
        if cfg.in_boss && cfg.high_roller {
            bps += 20;
        }
    }
    bps
}

fn compute_final_damage(damage: i32, mult_bps: u32, chip_pct: u32) -> i32 {
    if mult_bps == 0 {
        return 0;
    }
    let scaled = (f64::from(damage)
        * (f64::from(mult_bps) / 100.0)
        * (1.0 + f64::from(chip_pct) / 100.0))
        .round() as i32;
    scaled.max(1)
}

fn dice_roll_toast(
    face: u8,
    mult_bps: u32,
    stake_info: Option<(i32, u8, bool)>,
) -> (String, [u8; 3]) {
    let mult = f32::from(mult_bps as u16) / 100.0;
    let stake_suffix = match stake_info {
        Some((delta, hp_pct, true)) if delta < 0 => format!(" (-{hp_pct}%HP)"),
        Some((delta, _, _)) if delta < 0 => format!(" ({delta}卢恩)"),
        Some((delta, _, _)) if delta > 0 => format!(" (+{delta}卢恩)"),
        _ => String::new(),
    };
    match face {
        1 if mult_bps == 0 => (
            format!("命运骰子 1 · 哑火 ×0.00{stake_suffix}"),
            [232, 92, 92],
        ),
        1 => (
            format!("命运骰子 1 · ×{mult:.2}{stake_suffix}"),
            [224, 146, 118],
        ),
        2 => (
            format!("命运骰子 2 · ×{mult:.2}{stake_suffix}"),
            [204, 162, 124],
        ),
        3 => (
            format!("命运骰子 3 · ×{mult:.2}{stake_suffix}"),
            [224, 214, 192],
        ),
        4 => (
            format!("命运骰子 4 · ×{mult:.2}{stake_suffix}"),
            [152, 214, 162],
        ),
        5 => (
            format!("命运骰子 5 · 旺手 ×{mult:.2}{stake_suffix}"),
            [242, 214, 134],
        ),
        _ => (
            format!("命运骰子 6 · 大成功 ×{mult:.2}{stake_suffix}"),
            [255, 212, 96],
        ),
    }
}

fn try_take_bet_cooldown(now: u64) -> bool {
    let mut prev = LAST_BET_AT_MS.load(Ordering::Acquire);
    loop {
        if prev != 0 && now.saturating_sub(prev) < BET_COOLDOWN_MS {
            return false;
        }
        match LAST_BET_AT_MS.compare_exchange_weak(prev, now.max(1), Ordering::AcqRel, Ordering::Acquire)
        {
            Ok(_) => return true,
            Err(observed) => prev = observed,
        }
    }
}

fn try_take_ledger_hit_cooldown(now: u64) -> bool {
    let mut prev = LAST_LEDGER_HIT_MS.load(Ordering::Acquire);
    loop {
        if prev != 0 && now.saturating_sub(prev) < LEDGER_HIT_COOLDOWN_MS {
            return false;
        }
        match LAST_LEDGER_HIT_MS.compare_exchange_weak(
            prev,
            now.max(1),
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => return true,
            Err(observed) => prev = observed,
        }
    }
}

/// 双面硬币受击减伤：50% 触发；70%→减伤20%、20%→减伤50%、10%→免伤100%
pub fn double_coin_reduced_damage(damage: i32, roll_trigger: u64, roll_tier: u64) -> Option<(i32, u8)> {
    if damage <= 0 || (roll_trigger % 100) >= 50 {
        return None;
    }
    let tier = roll_tier % 100;
    let (cut_pct, next) = if tier < 70 {
        (20u8, (i64::from(damage) * 80 / 100).max(1) as i32)
    } else if tier < 90 {
        (50u8, (i64::from(damage) * 50 / 100).max(1) as i32)
    } else {
        (100u8, 0)
    };
    Some((next, cut_pct))
}

fn hit_rune_ready(target_bits: u64, now: u64) -> bool {
    let Ok(mut map) = hit_cooldowns().try_lock() else {
        return false;
    };
    if let Some(&last) = map.get(&target_bits)
        && now.saturating_sub(last) < HIT_RUNE_COOLDOWN_MS
    {
        return false;
    }
    if map.len() > 64 {
        map.retain(|_, &mut t| now.saturating_sub(t) < HIT_RUNE_COOLDOWN_MS * 4);
    }
    map.insert(target_bits, now);
    true
}

fn gambler_damage_filter(
    target_bits: u64,
    target_addr: usize,
    attacker_bits: Option<u64>,
    hp_before: i32,
    damage: i32,
) -> Option<i32> {
    if !ACTIVE.load(Ordering::Acquire) || damage <= 0 {
        return None;
    }
    let owner = OWNER_BITS.load(Ordering::Acquire);
    if owner == 0 {
        return None;
    }

    // 1) 玩家攻击敌人：命运骰子 + 筹码/账簿增伤 + 命中爆卢恩 + 庄家抽水 + 削尖骰角回精
    if attacker_bits == Some(owner) && target_bits != owner {
        let flags = EMBER_FLAGS.load(Ordering::Acquire);
        let held_runes = HELD_RUNES.load(Ordering::Acquire);
        let earned_runes = EARNED_RUNES.load(Ordering::Acquire);
        let in_combat = IN_COMBAT.load(Ordering::Acquire);
        let in_boss = IN_BOSS.load(Ordering::Acquire);
        let settle_runes = should_settle_combat_runes(in_combat);
        let cfg = DiceConfig::from_flags(flags, held_runes, earned_runes, in_boss);
        let now = UPTIME_MS.load(Ordering::Acquire).max(1);
        let debug_face = DEBUG_FORCED_FACE.load(Ordering::Acquire);
        let forced_debug = (1..=6).contains(&debug_face);
        let forced_jackpot = cfg.loaded_dice && now <= CRIT_OR_CHARGE_UNTIL_MS.load(Ordering::Acquire);
        let last_at = LAST_ROLL_AT_MS.load(Ordering::Acquire);
        let (face, mult_bps) = if !forced_debug && !forced_jackpot && now.saturating_sub(last_at) < DEBOUNCE_MS {
            (
                LAST_ROLL_FACE.load(Ordering::Acquire).max(1),
                LAST_ROLL_MULT_BPS.load(Ordering::Acquire),
            )
        } else {
            let streak = PITY_STREAK.load(Ordering::Acquire);
            let (face, next_streak) = if forced_debug {
                (
                    debug_face,
                    if debug_face == 6 { 0 } else { streak.saturating_add(1) },
                )
            } else {
                roll_dice_face(next_rand(), streak, cfg, forced_jackpot)
            };
            PITY_STREAK.store(next_streak, Ordering::Release);
            let mult_bps = dice_multiplier_bps(face, cfg);
            LAST_ROLL_AT_MS.store(now, Ordering::Release);
            LAST_ROLL_FACE.store(face, Ordering::Release);
            LAST_ROLL_MULT_BPS.store(mult_bps, Ordering::Release);
            if settle_runes && face == 6 && cfg.sharp_edges {
                PENDING_STAMINA_ADD.fetch_add(25, Ordering::Relaxed);
            }
            let stake_info = if settle_runes && try_take_bet_cooldown(now) {
                let (rune_delta, hp_pct) = dice_stake_for_face(face);
                if let Ok(mut q) = pending_stakes().try_lock()
                    && q.len() < 32
                {
                    q.push((rune_delta, hp_pct));
                    let paid_hp = rune_delta < 0 && cfg.held_runes < rune_delta.unsigned_abs();
                    Some((rune_delta, hp_pct, paid_hp))
                } else {
                    None
                }
            } else {
                None
            };
            let (msg, color) = dice_roll_toast(face, mult_bps, stake_info);
            hud::push_toast(msg, color);
            (face, mult_bps)
        };

        let ledger_pct = if cfg.golden_ledger {
            golden_ledger_bonus_percent(cfg.earned_runes)
        } else {
            0
        };
        let total_bonus_pct = chip_bonus_percent(cfg.held_runes) + ledger_pct;
        let final_damage = compute_final_damage(damage, mult_bps, total_bonus_pct);

        if settle_runes {
            if final_damage > 0 && hit_rune_ready(target_bits, now) {
                let chance = u64::from(cfg.hit_rune_chance());
                if (next_rand() % 100) < chance {
                    PENDING_RUNES_ADD.fetch_add(hit_rune_gain(final_damage), Ordering::Relaxed);
                }
            }
            if face == 6 && cfg.house_cut {
                PENDING_RUNES_ADD.fetch_add(house_cut_rune_gain(final_damage), Ordering::Relaxed);
            }
            if final_damage > 0 && cfg.golden_ledger && try_take_ledger_hit_cooldown(now) {
                PENDING_RUNES_ADD.fetch_add(golden_ledger_hit_runes(final_damage), Ordering::Relaxed);
            }
        }
        return Some(final_damage);
    }

    // 2) 玩家受击：双面硬币（三档减伤 + 每战一次 50% 致死留 1 血）
    if target_bits == owner && attacker_bits != Some(owner) {
        let flags = EMBER_FLAGS.load(Ordering::Acquire);
        if (flags & BIT_DOUBLE_COIN) == 0 {
            return None;
        }
        let mut effective_damage = damage;
        let mut modified = false;
        if let Some((reduced, cut_pct)) =
            double_coin_reduced_damage(damage, next_rand(), next_rand())
        {
            effective_damage = reduced;
            modified = true;
            if cut_pct == 100 {
                hud::push_toast("双面硬币 · 完全免伤！", [245, 224, 148]);
                return Some(0);
            }
        }
        let owner_addr = OWNER_ADDR.load(Ordering::Acquire);
        if target_addr != 0
            && target_addr == owner_addr
            && hp_before > 0
            && effective_damage >= hp_before
            && !COIN_LETHAL_USED.load(Ordering::Acquire)
            && (next_rand() % 100) < 50
            && COIN_LETHAL_USED
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
        {
            hud::push_toast("双面硬币：正面免死 · 保留 1 HP", [245, 204, 110]);
            return Some(hp_before - 1);
        }
        if modified {
            return Some(effective_damage);
        }
    }

    None
}

fn disable_runtime_hooks() {
    ACTIVE.store(false, Ordering::Release);
    OWNER_BITS.store(0, Ordering::Release);
    OWNER_ADDR.store(0, Ordering::Release);
    EARNED_RUNES.store(0, Ordering::Release);
    EMBER_FLAGS.store(0, Ordering::Release);
    IN_COMBAT.store(false, Ordering::Release);
    IN_BOSS.store(false, Ordering::Release);
    R2_HOLD_SINCE_MS.store(0, Ordering::Release);
    LAST_LEDGER_HIT_MS.store(0, Ordering::Release);
    if let Ok(mut q) = pending_stakes().try_lock() {
        q.clear();
    }
    damage_hook::set_filter(None);
    patches_talk_hook::set_fate_table_ready(false);
    hud::update(GamblerHudState::default());
    debug_panel::update(debug_panel::DebugPanelSnapshot::default());
}

fn reset_inactive_run_state() {
    if let Ok(mut rt) = runtime_state().lock() {
        rt.reset_for_new_run();
    }
    DEBUG_FORCED_FACE.store(0, Ordering::Release);
    patches_talk_hook::clear_pending_fate_table();
    let _ = debug_panel::take_commands();
    COIN_LETHAL_USED.store(false, Ordering::Release);
    PITY_STREAK.store(0, Ordering::Release);
    EARNED_RUNES.store(0, Ordering::Release);
    LAST_ROLL_AT_MS.store(0, Ordering::Release);
    LAST_BET_AT_MS.store(0, Ordering::Release);
    LAST_LEDGER_HIT_MS.store(0, Ordering::Release);
    LAST_ROLL_FACE.store(0, Ordering::Release);
    LAST_ROLL_MULT_BPS.store(100, Ordering::Release);
    PENDING_RUNES_ADD.store(0, Ordering::Relaxed);
    PENDING_STAMINA_ADD.store(0, Ordering::Relaxed);
    PENDING_EVENT_RUNES_DELTA.store(0, Ordering::Relaxed);
    PENDING_PCT_CUT_BPS.store(0, Ordering::Relaxed);
    disable_runtime_hooks();
}

fn read_ember_flags() -> u32 {
    let mut f = 0;
    if has_ember(ID_EMBER_DOUBLE_COIN) { f |= BIT_DOUBLE_COIN; }
    if has_ember(ID_EMBER_HOUSE_CUT) { f |= BIT_HOUSE_CUT; }
    if has_ember(ID_EMBER_LOADED_DICE) { f |= BIT_LOADED_DICE; }
    if has_ember(ID_EMBER_ALL_IN) { f |= BIT_ALL_IN; }
    if has_ember(ID_EMBER_SHARP_EDGES) { f |= BIT_SHARP_EDGES; }
    if has_ember(ID_EMBER_HIGH_ROLLER) { f |= BIT_HIGH_ROLLER; }
    if has_ember(ID_EMBER_GOLDEN_LEDGER) { f |= BIT_GOLDEN_LEDGER; }
    f
}

fn detect_gambler_inventory(world: &WorldChrMan) -> bool {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(player) = world.main_player.as_ref() else {
            return false;
        };
        let Ok(sickle) = ItemId::new(ItemCategory::Weapon, GAMBLER_SICKLE_RAW as u32) else {
            return false;
        };
        let Ok(hood) = ItemId::new(ItemCategory::Protector, GAMBLER_HOOD_RAW) else {
            return false;
        };
        let data = unsafe { player.player_game_data.as_ref() };
        let mut has_sickle = false;
        let mut has_hood = false;
        for entry in data.equipment.equip_inventory_data.items_data.items() {
            if entry.item_id == sickle && entry.quantity > 0 {
                has_sickle = true;
            } else if entry.item_id == hood && entry.quantity > 0 {
                has_hood = true;
            }
            if has_sickle && has_hood {
                return true;
            }
        }
        false
    }))
    .unwrap_or(false)
}

fn read_cstr(ptr: *const c_char) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    unsafe { CStr::from_ptr(ptr) }
        .to_str()
        .ok()
        .map(str::to_owned)
}

extern "C" fn hook_on_run_start(ctx: *const TowerRunContext) {
    let Some(ctx) = (unsafe { ctx.as_ref() }) else {
        return;
    };
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let has_persisted = has_state_flag(KEY_GAMBLER_SEED) || has_state_flag(KEY_STATS_SEED);
        let same_run = runtime_state()
            .lock()
            .map(|mut rt| rt.handle_run_start(ctx.snapshot.seed, ctx.snapshot.act, has_persisted))
            .unwrap_or(false);

        COIN_LETHAL_USED.store(false, Ordering::Release);
        PITY_STREAK.store(0, Ordering::Release);
        IN_COMBAT.store(false, Ordering::Release);
        R2_HOLD_SINCE_MS.store(0, Ordering::Release);

        if !same_run {
            EARNED_RUNES.store(0, Ordering::Release);
            LAST_ROLL_AT_MS.store(0, Ordering::Release);
            LAST_BET_AT_MS.store(0, Ordering::Release);
            LAST_LEDGER_HIT_MS.store(0, Ordering::Release);
            LAST_ROLL_FACE.store(0, Ordering::Release);
            LAST_ROLL_MULT_BPS.store(100, Ordering::Release);
            PENDING_RUNES_ADD.store(0, Ordering::Relaxed);
            PENDING_STAMINA_ADD.store(0, Ordering::Relaxed);
            PENDING_EVENT_RUNES_DELTA.store(0, Ordering::Relaxed);
            PENDING_PCT_CUT_BPS.store(0, Ordering::Relaxed);
            if let Ok(mut q) = pending_stakes().try_lock() {
                q.clear();
            }
        }

        if ctx.snapshot.base_class_index != BASE_CLASS_VAGABOND {
            disable_runtime_hooks();
        }
    }));
}

fn ember_display_name(id: &str) -> &'static str {
    match id {
        ID_EMBER_DOUBLE_COIN => "双面硬币",
        ID_EMBER_HOUSE_CUT => "庄家抽水",
        ID_EMBER_LOADED_DICE => "出千",
        ID_EMBER_ALL_IN => "孤注一掷",
        ID_EMBER_SHARP_EDGES => "削尖骰角",
        ID_EMBER_HIGH_ROLLER => "贪婪庄家",
        ID_EMBER_GOLDEN_LEDGER => "黄金账簿",
        _ => "赌徒专属余烬",
    }
}

fn execute_gambler_fate_table() {
    if (next_rand() % 100) < 50 {
        PENDING_EVENT_RUNES_DELTA.fetch_add(6_000, Ordering::Relaxed);
        hud::push_toast("命运赌桌：大吉 +6,000 卢恩", [245, 204, 110]);
        show_notice("【命运赌桌】鸿运当头！直接赢走 +6,000 卢恩筹码", 4500);
    } else {
        let unowned: Vec<&str> = ALL_EMBER_IDS
            .iter()
            .copied()
            .filter(|id| !has_ember(id))
            .collect();
        if unowned.is_empty() {
            PENDING_EVENT_RUNES_DELTA.fetch_add(3_000, Ordering::Relaxed);
            hud::push_toast("命运赌桌：余烬已满 +3,000 卢恩", [245, 204, 110]);
            show_notice("【命运赌桌】赌徒余烬已集齐，庄家折现 +3,000 卢恩", 4500);
        } else {
            PENDING_PCT_CUT_BPS.store(25, Ordering::Release);
            let pick = unowned[(next_rand() as usize) % unowned.len()];
            let name = ember_display_name(pick);
            grant_ember(pick);
            hud::push_toast(format!("命运赌桌：换得「{name}」"), [220, 168, 240]);
            show_notice(
                &format!("【命运赌桌】押上 25% 持有卢恩，换得赌徒专属余烬「{name}」！"),
                4500,
            );
        }
    }
}

extern "C" fn hook_on_room_enter(ctx: *const TowerRoomContext) {
    let Some(ctx) = (unsafe { ctx.as_ref() }) else {
        return;
    };
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if let Ok(mut rt) = runtime_state().lock() {
            rt.last_room_kind = ctx.room_kind;
            let nkey = (ctx.snapshot.seed, ctx.snapshot.act, ctx.snapshot.node_id);
            if rt.last_node_key != Some(nkey) {
                rt.last_node_key = Some(nkey);
                COIN_LETHAL_USED.store(false, Ordering::Release);
                PITY_STREAK.store(0, Ordering::Release);
            }
        }

        if let Some(ev_id) = read_cstr(ctx.custom_event_id)
            && ev_id == ID_EVENT_FATE_TABLE
        {
            let ev_key = event_node_key(ctx.snapshot.seed, ctx.snapshot.act, ctx.snapshot.node_id);
            let already_done = runtime_state()
                .lock()
                .ok()
                .is_some_and(|rt| rt.last_event_node.as_deref() == Some(ev_key.as_str()))
                || get_state_string(KEY_LAST_EVENT_NODE).as_deref() == Some(ev_key.as_str());
            if already_done {
                return;
            }
            if let Ok(mut rt) = runtime_state().lock() {
                rt.last_event_node = Some(ev_key.clone());
            }
            set_state_string(KEY_LAST_EVENT_NODE, &ev_key);

            let is_gambler = if HAS_CLASS_RULES.load(Ordering::Acquire) {
                active_custom_class_id().as_deref() == Some(ID_GAMBLER_CLASS)
            } else {
                runtime_state()
                    .lock()
                    .ok()
                    .is_some_and(|rt| rt.active_seed == Some(ctx.snapshot.seed))
                    || has_state_flag(KEY_GAMBLER_SEED)
            };
            if !is_gambler {
                // 其他职业遇到命运赌桌也可小赌一把：+2,000 卢恩或抽取一枚可用余烬
                PENDING_EVENT_RUNES_DELTA.fetch_add(2_000, Ordering::Relaxed);
                show_notice("【命运赌桌】庄家赠予见面筹码 +2,000 卢恩", 4000);
                return;
            }
            execute_gambler_fate_table();
        }
    }));
}

extern "C" fn hook_on_tick(ctx: *const TowerTickContext) {
    let Some(ctx) = (unsafe { ctx.as_ref() }) else {
        return;
    };
    UPTIME_MS.store(ctx.uptime_ms, Ordering::Relaxed);

    if ctx.snapshot.active == 0 {
        reset_inactive_run_state();
        return;
    }

    let _ = catch_unwind(AssertUnwindSafe(|| {
        let seed = ctx.snapshot.seed;
        let act = ctx.snapshot.act;
        let Ok(world) = (unsafe { WorldChrMan::instance_mut() }) else {
            return;
        };

        // 先落盘全局问号事件房的卢恩变动（修复非赌徒职业触发「命运赌桌 +2,000 卢恩」后被提前 return 吞钱的问题）
        if let Some(player) = world.main_player.as_mut()
            && !player.chr_ins.chr_flags1c5.death_flag()
            && player.chr_ins.modules.data.hp > 0
        {
            let ev_delta = PENDING_EVENT_RUNES_DELTA.swap(0, Ordering::AcqRel);
            if ev_delta != 0 {
                let data = unsafe { player.player_game_data.as_mut() };
                if ev_delta > 0 {
                    data.rune_count = data.rune_count.saturating_add(ev_delta as u32).min(999_999_999);
                } else {
                    data.rune_count = data.rune_count.saturating_sub(ev_delta.unsigned_abs());
                }
            }
        }

        let (is_gambler, stats_done, kit_done, ash_done, all_in_done, room_kind) = {
            let Ok(mut rt) = runtime_state().lock() else {
                return;
            };
            if rt.not_gambler_seed == Some(seed) {
                return;
            }
            let confirmed =
                is_run_flag_set(rt.active_seed, seed, has_state_flag(KEY_GAMBLER_SEED));
            let stats_done =
                is_initial_setup_done(rt.stats_applied_seed, seed, has_state_flag(KEY_STATS_SEED), act);
            let kit_done =
                is_initial_setup_done(rt.kit_granted_seed, seed, has_state_flag(KEY_KIT_SEED), act);
            let ash_done =
                is_initial_setup_done(rt.ash_granted_seed, seed, has_state_flag(KEY_ASH_SEED), act);
            let all_in_done =
                is_run_flag_set(rt.all_in_wiped_seed, seed, has_state_flag(KEY_ALL_IN_WIPED));

            if confirmed {
                rt.active_seed = Some(seed);
            }
            if stats_done {
                rt.stats_applied_seed = Some(seed);
            }
            if kit_done {
                rt.kit_granted_seed = Some(seed);
            }
            if ash_done {
                rt.ash_granted_seed = Some(seed);
            }
            if all_in_done {
                rt.all_in_wiped_seed = Some(seed);
            }
            (
                confirmed,
                stats_done,
                kit_done,
                ash_done,
                all_in_done,
                rt.last_room_kind,
            )
        };

        if HAS_CLASS_RULES.load(Ordering::Acquire) {
            if !is_gambler {
                match active_custom_class_id().as_deref() {
                    Some(ID_GAMBLER_CLASS) => {
                        set_state_u64(KEY_GAMBLER_SEED, seed);
                        if let Ok(mut rt) = runtime_state().lock() {
                            rt.active_seed = Some(seed);
                        }
                        if act == 1 {
                            show_notice(
                                "【赌徒已就位】命运骰子 & 筹码赌局激活（全属性 12 · 开局 +500 卢恩保底）",
                                4500,
                            );
                        }
                        emit_log(format!("gambler v145 run confirmed seed={seed}"));
                    }
                    Some(_) => {
                        if let Ok(mut rt) = runtime_state().lock() {
                            rt.not_gambler_seed = Some(seed);
                        }
                        disable_runtime_hooks();
                        return;
                    }
                    None => {
                        if ctx.snapshot.in_combat != 0 {
                            if let Ok(mut rt) = runtime_state().lock() {
                                rt.not_gambler_seed = Some(seed);
                            }
                        }
                        disable_runtime_hooks();
                        return;
                    }
                }
            }
        } else if !is_gambler {
            if ctx.snapshot.base_class_index != BASE_CLASS_VAGABOND {
                if let Ok(mut rt) = runtime_state().lock() {
                    rt.not_gambler_seed = Some(seed);
                }
                disable_runtime_hooks();
                return;
            }
            if detect_gambler_inventory(world) {
                set_state_u64(KEY_GAMBLER_SEED, seed);
                if let Ok(mut rt) = runtime_state().lock() {
                    rt.active_seed = Some(seed);
                }
                if act == 1 {
                    show_notice(
                        "【赌徒已就位】命运骰子 & 筹码赌局激活（全属性 12 · 开局 +500 卢恩保底）",
                        4500,
                    );
                }
                emit_log(format!("gambler run detected seed={seed}"));
            } else {
                // 等待开局发装完成前的最初几帧，若进入战斗仍非赌徒才放行
                if ctx.snapshot.in_combat != 0 {
                    if let Ok(mut rt) = runtime_state().lock() {
                        rt.not_gambler_seed = Some(seed);
                    }
                    disable_runtime_hooks();
                }
                return;
            }
        }

        let Some(player) = world.main_player.as_mut() else {
            disable_runtime_hooks();
            return;
        };
        if player.chr_ins.chr_flags1c5.death_flag() || player.chr_ins.modules.data.hp <= 0 {
            ACTIVE.store(false, Ordering::Release);
            damage_hook::set_filter(None);
            return;
        }

        let data = unsafe { player.player_game_data.as_mut() };

        // 开局一次性把全 8 项基础属性调整为 12（等级 17），并赠送 +500 卢恩启动筹码保底
        if !stats_done {
            data.vigor = GAMBLER_STAT;
            data.mind = GAMBLER_STAT;
            data.endurance = GAMBLER_STAT;
            data.strength = GAMBLER_STAT;
            data.dexterity = GAMBLER_STAT;
            data.intelligence = GAMBLER_STAT;
            data.faith = GAMBLER_STAT;
            data.arcane = GAMBLER_STAT;
            data.level = GAMBLER_LEVEL;
            data.rune_count = data.rune_count.saturating_add(GAMBLER_START_RUNES).min(999_999_999);
            set_state_u64(KEY_STATS_SEED, seed);
            if let Ok(mut rt) = runtime_state().lock() {
                rt.stats_applied_seed = Some(seed);
                rt.last_observed_runes = Some((seed, data.rune_count));
            }
        }

        // 仅在不支持 TowerClassRulesV1 的旧宿主（v142）下手动补发小圆盾与皮革三件套
        if !HAS_CLASS_RULES.load(Ordering::Acquire) && !kit_done {
            give_item(GAMBLER_BUCKLER_RAW, 1, -1);
            for &armor_id in &GAMBLER_EXTRA_ARMOR_IDS {
                give_item((0x1000_0000 | armor_id) as i32, 1, -1);
            }
            set_state_u64(KEY_KIT_SEED, seed);
            if let Ok(mut rt) = runtime_state().lock() {
                rt.kit_granted_seed = Some(seed);
            }
        }

        // 补齐起手武器（庆典小镰刀）与盾牌（小圆盾）的原版随机战灰，并自动装入 R1/L1、清理白板旧件
        let pending_swap = runtime_state()
            .lock()
            .ok()
            .and_then(|mut rt| rt.pending_ash_swap.take());
        if let Some(mut swap) = pending_swap {
            if swap.seed == seed {
                match starting_ash::step_pending_swap(data, &mut swap) {
                    starting_ash::SwapProgress::Waiting => {
                        if let Ok(mut rt) = runtime_state().lock() {
                            rt.pending_ash_swap = Some(swap);
                        }
                    }
                    starting_ash::SwapProgress::Completed { equipped, removed_old } => {
                        emit_log(format!(
                            "gambler starting ash ready seed={seed} wep_gem={} shd_gem={} equipped={equipped} removed_old={removed_old}",
                            swap.wep_gem, swap.shield_gem
                        ));
                        if equipped {
                            hud::push_toast("起手装备已附带随机战灰", [228, 198, 136]);
                        } else {
                            hud::push_toast("随机战灰装备已发入背包", [228, 198, 136]);
                        }
                    }
                    starting_ash::SwapProgress::TimedOut => {
                        emit_log(format!("gambler starting ash swap timed out seed={seed}"));
                    }
                }
            }
        } else if !ash_done
            && ctx.snapshot.in_combat == 0
            && (HAS_CLASS_RULES.load(Ordering::Acquire) || kit_done)
            && let Some(swap) = starting_ash::try_begin_upgrade(
                data,
                seed,
                GAMBLER_SICKLE_RAW,
                GAMBLER_BUCKLER_RAW,
                give_item,
            )
        {
            set_state_u64(KEY_ASH_SEED, seed);
            emit_log(format!(
                "gambler starting ash rolled seed={seed} wep_gem={} shd_gem={}",
                swap.wep_gem, swap.shield_gem
            ));
            if let Ok(mut rt) = runtime_state().lock() {
                rt.ash_granted_seed = Some(seed);
                rt.pending_ash_swap = Some(swap);
            }
        }

        let flags = read_ember_flags();

        // 孤注一掷：首次生效时清零持有卢恩，并在持有期间持续锁定圣杯瓶数量为 0
        if (flags & BIT_ALL_IN) != 0 {
            if !all_in_done {
                data.rune_count = 0;
                data.max_hp_flask = 0;
                data.max_fp_flask = 0;
                set_state_u64(KEY_ALL_IN_WIPED, seed);
                if let Ok(mut rt) = runtime_state().lock() {
                    rt.all_in_wiped_seed = Some(seed);
                }
                hud::push_toast("孤注一掷：圣杯瓶与卢恩归零！", [235, 92, 78]);
                show_notice("【孤注一掷】圣杯瓶锁定清零且初始卢恩归零！骰子下限 ×1.00 · 大成功 ×2.00", 4500);
            } else {
                data.max_hp_flask = 0;
                data.max_fp_flask = 0;
            }
        }

        // 帕琪（骰子赌徒）处专属第 3 按钮「命运赌桌」：每个问号事件节点限用一次
        let mut patches_used = true;
        if ctx.snapshot.node_id != u32::MAX && ctx.snapshot.in_combat == 0 {
            let patches_key = event_node_key(seed, act, ctx.snapshot.node_id);
            patches_used = runtime_state()
                .lock()
                .ok()
                .is_some_and(|rt| rt.last_patches_fate_node.as_deref() == Some(patches_key.as_str()));
            if !patches_used
                && get_state_string(KEY_PATCHES_FATE_NODE).as_deref() == Some(patches_key.as_str())
            {
                if let Ok(mut rt) = runtime_state().lock() {
                    rt.last_patches_fate_node = Some(patches_key.clone());
                }
                patches_used = true;
            }
            if !patches_used && patches_talk_hook::take_pending_fate_table() {
                if let Ok(mut rt) = runtime_state().lock() {
                    rt.last_patches_fate_node = Some(patches_key.clone());
                }
                set_state_string(KEY_PATCHES_FATE_NODE, &patches_key);
                execute_gambler_fate_table();
                patches_used = true;
            }
            patches_talk_hook::set_fate_table_ready(!patches_used);
        } else {
            patches_talk_hook::set_fate_table_ready(false);
        }

        // 调试伴生台指令（仅在调试模式呼出浮窗点击后产生）
        let mut debug_earned_override: Option<u64> = None;
        for cmd in debug_panel::take_commands() {
            match cmd {
                debug_panel::DebugCommand::SetForcedFace(face) => {
                    DEBUG_FORCED_FACE.store(if (1..=6).contains(&face) { face } else { 0 }, Ordering::Release);
                    hud::push_toast(
                        if (1..=6).contains(&face) {
                            format!("调试：锁定骰面 {face} 点")
                        } else {
                            "调试：恢复随机骰面".to_owned()
                        },
                        [245, 204, 110],
                    );
                }
                debug_panel::DebugCommand::GrantEmber(id) => {
                    grant_ember(id);
                    hud::push_toast(format!("调试：发放「{}」", ember_display_name(id)), [220, 168, 240]);
                }
                debug_panel::DebugCommand::GrantAllEmbers => {
                    for id in ALL_EMBER_IDS {
                        grant_ember(id);
                    }
                    hud::push_toast("调试：已发放全部 7 枚赌徒余烬", [220, 168, 240]);
                }
                debug_panel::DebugCommand::TriggerFateTable => {
                    execute_gambler_fate_table();
                }
                debug_panel::DebugCommand::ResetPatchesFateNode => {
                    if let Ok(mut rt) = runtime_state().lock() {
                        rt.last_patches_fate_node = None;
                    }
                    set_state_string(KEY_PATCHES_FATE_NODE, "");
                    patches_used = false;
                    if ctx.snapshot.node_id != u32::MAX && ctx.snapshot.in_combat == 0 {
                        patches_talk_hook::set_fate_table_ready(true);
                    }
                    hud::push_toast("调试：已重置本节点帕琪赌桌", [152, 214, 162]);
                }
                debug_panel::DebugCommand::SetEarnedRunes(val) => {
                    debug_earned_override = Some(val);
                    hud::push_toast(format!("调试：黄金账簿累计设为 {val}"), [245, 204, 110]);
                }
                debug_panel::DebugCommand::AddEarnedRunes(delta) => {
                    let cur = debug_earned_override.unwrap_or_else(|| {
                        runtime_state()
                            .lock()
                            .map(|rt| rt.total_earned_runes)
                            .unwrap_or(0)
                    });
                    let next_val = cur.saturating_add(delta);
                    debug_earned_override = Some(next_val);
                    hud::push_toast(format!("调试：黄金账簿 +{delta}（{next_val}）"), [245, 204, 110]);
                }
                debug_panel::DebugCommand::AddRunes(amount) => {
                    data.rune_count = data.rune_count.saturating_add(amount).min(999_999_999);
                    hud::push_toast(format!("调试：卢恩 +{amount}"), [245, 204, 110]);
                }
                debug_panel::DebugCommand::ClearRunes => {
                    data.rune_count = 0;
                    hud::push_toast("调试：卢恩已清零", [235, 92, 78]);
                }
                debug_panel::DebugCommand::ResetPityAndCoin => {
                    PITY_STREAK.store(0, Ordering::Release);
                    COIN_LETHAL_USED.store(false, Ordering::Release);
                    hud::push_toast("调试：保底计数与硬币免死已重置", [152, 214, 162]);
                }
            }
        }
        if let Some(earned_val) = debug_earned_override {
            if let Ok(mut rt) = runtime_state().lock() {
                rt.total_earned_runes = earned_val;
                rt.persisted_earned_runes = earned_val;
                rt.last_observed_runes = Some((seed, data.rune_count));
            }
            set_state_u64(KEY_EARNED_SEED, seed);
            set_state_u64(KEY_EARNED_RUNES, earned_val);
        }

        // 主线程安全落盘卢恩、赌局奖惩与精力增量
        let pct_cut = PENDING_PCT_CUT_BPS.swap(0, Ordering::AcqRel);
        if pct_cut > 0 {
            let cut = ((u64::from(data.rune_count) * u64::from(pct_cut)) / 100) as u32;
            data.rune_count = data.rune_count.saturating_sub(cut);
        }
        let ev_delta = PENDING_EVENT_RUNES_DELTA.swap(0, Ordering::AcqRel);
        if ev_delta > 0 {
            data.rune_count = data.rune_count.saturating_add(ev_delta as u32).min(999_999_999);
        } else if ev_delta < 0 {
            data.rune_count = data.rune_count.saturating_sub(ev_delta.unsigned_abs());
        }
        let rune_add = PENDING_RUNES_ADD.swap(0, Ordering::AcqRel);
        if rune_add > 0 {
            data.rune_count = data.rune_count.saturating_add(rune_add).min(999_999_999);
        }
        let stakes: Vec<(i32, u8)> = pending_stakes()
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();
        for (rune_delta, hp_pct) in stakes {
            let v = &mut player.chr_ins.modules.data;
            let (next_runes, next_hp) =
                settle_dice_stake(data.rune_count, v.max_hp, v.hp, rune_delta, hp_pct);
            data.rune_count = next_runes;
            v.hp = next_hp;
        }
        let stam_add = PENDING_STAMINA_ADD.swap(0, Ordering::AcqRel);
        if stam_add > 0 {
            let v = &mut player.chr_ins.modules.data;
            v.stamina = (v.stamina + stam_add).min(v.max_stamina);
        }

        // 统计本局累计获取卢恩（只增不减，消费卢恩不重置，用于「黄金账簿」）
        let mut persist_earned: Option<u64> = None;
        let total_earned = if let Ok(mut rt) = runtime_state().lock() {
            match rt.last_observed_runes {
                Some((obs_seed, prev_runes)) if obs_seed == seed => {
                    if data.rune_count > prev_runes {
                        let gain = u64::from(data.rune_count - prev_runes).min(MAX_SINGLE_TICK_EARNED_TRACK);
                        rt.total_earned_runes = rt.total_earned_runes.saturating_add(gain);
                    }
                    rt.last_observed_runes = Some((seed, data.rune_count));
                    if rt.total_earned_runes >= rt.persisted_earned_runes.saturating_add(500) {
                        rt.persisted_earned_runes = rt.total_earned_runes;
                        persist_earned = Some(rt.total_earned_runes);
                    }
                }
                _ => {
                    let restored = get_state_u64(KEY_EARNED_RUNES).unwrap_or(0);
                    rt.total_earned_runes = restored;
                    rt.persisted_earned_runes = restored;
                    rt.last_observed_runes = Some((seed, data.rune_count));
                }
            }
            rt.total_earned_runes
        } else {
            EARNED_RUNES.load(Ordering::Acquire)
        };
        if let Some(earned_val) = persist_earned {
            set_state_u64(KEY_EARNED_SEED, seed);
            set_state_u64(KEY_EARNED_RUNES, earned_val);
        }

        // 更新「出千」处决/蓄力重击锁存窗口（要求持续按住 R2 >= 350ms 或处于蓄力特效 100280）
        let throwing = unsafe {
            std::ptr::addr_of!(player.chr_ins.modules.throw.throw_node.throw_state)
                .cast::<u32>()
                .read()
        } == 3
            || player
                .chr_ins
                .modules
                .action_flag
                .action_modifiers_flags
                .invincible_during_throw_attacker();
        let holding_r2 = player.chr_ins.modules.action_request.action_requests.r2();
        let charged_r2 = if holding_r2 {
            let since = R2_HOLD_SINCE_MS.load(Ordering::Relaxed);
            let start = if since == 0 {
                let t = ctx.uptime_ms.max(1);
                R2_HOLD_SINCE_MS.store(t, Ordering::Relaxed);
                t
            } else {
                since
            };
            ctx.uptime_ms.saturating_sub(start) >= R2_CHARGE_HOLD_MS
        } else {
            R2_HOLD_SINCE_MS.store(0, Ordering::Relaxed);
            false
        };
        let charging_heavy = charged_r2
            || player
                .chr_ins
                .special_effect
                .entries()
                .any(|e| e.param_id == HEAVY_CHARGE_SPEFFECT);
        if throwing || charging_heavy {
            CRIT_OR_CHARGE_UNTIL_MS.store(ctx.uptime_ms.saturating_add(CRIT_CHARGE_LATCH_MS), Ordering::Release);
        }

        let owner_bits = unsafe {
            std::ptr::read_unaligned((&player.chr_ins.field_ins_handle as *const FieldInsHandle).cast::<u64>())
        };
        OWNER_BITS.store(owner_bits, Ordering::Release);
        OWNER_ADDR.store(std::ptr::from_ref(&player.chr_ins) as usize, Ordering::Release);
        HELD_RUNES.store(data.rune_count, Ordering::Release);
        EARNED_RUNES.store(total_earned, Ordering::Release);
        EMBER_FLAGS.store(flags, Ordering::Release);
        IN_COMBAT.store(ctx.snapshot.in_combat != 0, Ordering::Release);
        IN_BOSS.store(room_kind == 3, Ordering::Release);

        let hook_ok = HOOK_INSTALLED.load(Ordering::Acquire);
        if hook_ok {
            ACTIVE.store(true, Ordering::Release);
            damage_hook::set_filter(Some(gambler_damage_filter));
        }

        let fe_visible = unsafe { CSFeManImp::instance() }
            .ok()
            .is_none_or(|fe| fe.hud_state != CSFeManHudState::HideAll);
        let golden_ledger = (flags & BIT_GOLDEN_LEDGER) != 0;

        hud::update(GamblerHudState {
            visible: fe_visible,
            chip_pct: chip_bonus_percent(data.rune_count),
            golden_ledger,
            ledger_pct: golden_ledger_bonus_percent(total_earned),
            double_coin: (flags & BIT_DOUBLE_COIN) != 0,
            coin_used: COIN_LETHAL_USED.load(Ordering::Relaxed),
            all_in: (flags & BIT_ALL_IN) != 0,
            last_face: LAST_ROLL_FACE.load(Ordering::Relaxed),
            last_mult_bps: LAST_ROLL_MULT_BPS.load(Ordering::Relaxed),
            hook_active: hook_ok,
        });

        debug_panel::update(debug_panel::DebugPanelSnapshot {
            run_active: true,
            is_gambler: true,
            in_combat: ctx.snapshot.in_combat != 0,
            held_runes: data.rune_count,
            chip_pct: chip_bonus_percent(data.rune_count),
            earned_runes: total_earned,
            ledger_pct: golden_ledger_bonus_percent(total_earned),
            ember_flags: flags,
            last_face: LAST_ROLL_FACE.load(Ordering::Relaxed),
            last_mult_bps: LAST_ROLL_MULT_BPS.load(Ordering::Relaxed),
            pity_streak: PITY_STREAK.load(Ordering::Relaxed),
            coin_used: COIN_LETHAL_USED.load(Ordering::Relaxed),
            forced_face: DEBUG_FORCED_FACE.load(Ordering::Relaxed),
            patches_hook_ok: TALK_HOOK_INSTALLED.load(Ordering::Relaxed),
            patches_used,
        });
    }));
}

#[unsafe(no_mangle)]
pub extern "C" fn erdtree_tower_plugin_init(api: *const TowerPluginApiV1) -> i32 {
    let Some(api_ref) = (unsafe { api.as_ref() }) else {
        return TOWER_ERR_INVALID_ARG;
    };
    const BASE_V1_SIZE: usize = std::mem::offset_of!(TowerPluginApiV1, register_image);
    const ART_V1_SIZE: usize =
        std::mem::offset_of!(TowerPluginApiV1, set_class_art) + std::mem::size_of::<usize>();
    const CLASS_RULES_V1_SIZE: usize =
        std::mem::offset_of!(TowerPluginApiV1, get_custom_class_id) + std::mem::size_of::<usize>();

    if api_ref.api_version != API_VERSION || (api_ref.struct_size as usize) < BASE_V1_SIZE {
        return TOWER_ERR_INVALID_ARG;
    }

    let desc = TowerModDesc {
        id: c"tyh050828.gambler".as_ptr(),
        version: c"1.1.6".as_ptr(),
        name: c"赌徒职业（Demo）".as_ptr(),
        author: c"蓝波大人".as_ptr(),
        scope: SCOPE_GAMEPLAY,
    };
    let handle = (api_ref.register_mod)(&desc);
    if handle < 0 {
        return handle;
    }
    HOST_API.store(api as usize, Ordering::Release);
    MOD_HANDLE.store(handle, Ordering::Release);

    let supports_class_rules = (api_ref.struct_size as usize) >= CLASS_RULES_V1_SIZE
        && api_ref.set_class_rules.is_some()
        && api_ref.get_custom_class_id.is_some();

    let (items_ptr, items_len) = if supports_class_rules {
        (std::ptr::null(), 0u32)
    } else {
        (STARTING_ITEMS.as_ptr(), STARTING_ITEMS.len() as u32)
    };

    let custom_class = TowerClassDef {
        id: c"tyh050828.gambler:gambler".as_ptr(),
        name: c"赌徒 (Demo)".as_ptr(),
        role: c"全能赌客 · 骰子筹码".as_ptr(),
        passive_name: c"命运骰子 / 筹码赌局".as_ptr(),
        passive_desc: c"开局+500卢恩；命中掷1~6点(0x~1.65x，0伤保硬直)；上下三点对称奖惩±60/120/200卢恩；每4000卢恩+2%伤(上限20%)"
            .as_ptr(),
        base_class_index: BASE_CLASS_VAGABOND,
        starting_talisman: GAMBLER_TALISMAN,
        starting_items: items_ptr,
        starting_item_count: items_len,
    };
    let _ = (api_ref.register_class)(handle, &custom_class);

    if supports_class_rules && let Some(set_rules) = api_ref.set_class_rules {
        let rules = gambler_class_rules();
        if set_rules(handle, c"tyh050828.gambler:gambler".as_ptr(), &rules) == TOWER_OK {
            HAS_CLASS_RULES.store(true, Ordering::Release);
        }
    }

    let class_mask = 1u8 << BASE_CLASS_VAGABOND;
    let embers = [
        TowerEmberDef {
            id: c"tyh050828.gambler:double_coin".as_ptr(),
            name: c"双面硬币".as_ptr(),
            effect: c"致死 50% 留1血（每战1次）\n受击 50% 触发硬币减伤\n20%/50%/100% 减伤概率 70%/20%/10%".as_ptr(),
            quality: 2,
            class_mask,
            weight: 120,
        },
        TowerEmberDef {
            id: c"tyh050828.gambler:house_cut".as_ptr(),
            name: c"庄家抽水".as_ptr(),
            effect: c"掷出大成功额外掉落本次伤害 20% 卢恩\n持卢恩 ≥ 30000 时\n大成功倍率额外 +0.25".as_ptr(),
            quality: 2,
            class_mask,
            weight: 120,
        },
        TowerEmberDef {
            id: c"tyh050828.gambler:loaded_dice".as_ptr(),
            name: c"出千".as_ptr(),
            effect: c"移除骰子 1 点（不再哑火）\n致命一击与蓄力重击\n必定视为大成功（6 点）".as_ptr(),
            quality: 2,
            class_mask,
            weight: 120,
        },
        TowerEmberDef {
            id: c"tyh050828.gambler:all_in".as_ptr(),
            name: c"孤注一掷".as_ptr(),
            effect: c"红蓝圣杯瓶锁定清零且持有卢恩归零\n骰子下限抬高至 ×1.00\n大成功倍率提升至 ×2.00".as_ptr(),
            quality: 3,
            class_mask,
            weight: 85,
        },
        TowerEmberDef {
            id: c"tyh050828.gambler:sharp_edges".as_ptr(),
            name: c"削尖骰角".as_ptr(),
            effect: c"1 点最低倍率升至 ×0.40\n第 7 击必保底大成功\n掷出 6 点额外回复 25 点精力".as_ptr(),
            quality: 2,
            class_mask,
            weight: 95,
        },
        TowerEmberDef {
            id: c"tyh050828.gambler:high_roller".as_ptr(),
            name: c"贪婪庄家".as_ptr(),
            effect: c"攻击命中爆卢恩概率提升至 35%\nBoss 战内大成功倍率额外 +0.20".as_ptr(),
            quality: 3,
            class_mask,
            weight: 75,
        },
        TowerEmberDef {
            id: c"tyh050828.gambler:golden_ledger".as_ptr(),
            name: c"黄金账簿".as_ptr(),
            effect: c"战斗命中按伤害额外获卢恩(边际递减，单次≤220，1s CD)\n累计获取卢恩永久增伤(消费不重置，分段递减)\n最高 +25% 全伤害（18万累计卢恩封顶）".as_ptr(),
            quality: 3,
            class_mask,
            weight: 80,
        },
    ];
    for e in &embers {
        let _ = (api_ref.register_ember)(handle, e);
    }

    // 兼容未来 v143+ 宿主的自定义立绘与余烬图标接口（v142 安全跳过）
    if (api_ref.struct_size as usize) >= ART_V1_SIZE
        && let (Some(reg_img), Some(set_ember), Some(set_art)) = (
            api_ref.register_image,
            api_ref.set_ember_icon,
            api_ref.set_class_art,
        )
    {
        if reg_img(
            handle,
            c"tyh050828.gambler:class_art".as_ptr(),
            GAMBLER_ART_RGBA.as_ptr(),
            512,
            512,
        ) == TOWER_OK
        {
            let _ = set_art(
                handle,
                c"tyh050828.gambler:gambler".as_ptr(),
                c"tyh050828.gambler:class_art".as_ptr(),
            );
        }
        let icon_pairs = [
            (
                c"tyh050828.gambler:icon_990051".as_ptr(),
                EMBER_ICON_DOUBLE_COIN,
                c"tyh050828.gambler:double_coin".as_ptr(),
            ),
            (
                c"tyh050828.gambler:icon_990052".as_ptr(),
                EMBER_ICON_HOUSE_CUT,
                c"tyh050828.gambler:house_cut".as_ptr(),
            ),
            (
                c"tyh050828.gambler:icon_990053".as_ptr(),
                EMBER_ICON_LOADED_DICE,
                c"tyh050828.gambler:loaded_dice".as_ptr(),
            ),
            (
                c"tyh050828.gambler:icon_990054".as_ptr(),
                EMBER_ICON_ALL_IN,
                c"tyh050828.gambler:all_in".as_ptr(),
            ),
        ];
        for (img_name, bytes, ember_id) in icon_pairs {
            if reg_img(handle, img_name, bytes.as_ptr(), 160, 160) == TOWER_OK {
                let _ = set_ember(handle, ember_id, img_name);
            }
        }
    }

    let event = TowerEventDef {
        id: c"tyh050828.gambler:fate_table".as_ptr(),
        title: c"命运赌桌".as_ptr(),
        desc: c"庄家掷出一枚金色筹码：半数概率白赢 6000 卢恩，半数概率押上 25% 卢恩换取赌徒专属余烬".as_ptr(),
        weight: 90,
        min_act: 1,
    };
    let _ = (api_ref.register_event)(handle, &event);
    let _ = (api_ref.register_fmg_text)(patches_talk_hook::FATE_TABLE_OPTION_FMG, c"命运赌桌".as_ptr());

    let hooks = TowerHooksV1 {
        on_tick: Some(hook_on_tick),
        on_run_start: Some(hook_on_run_start),
        on_room_enter: Some(hook_on_room_enter),
        on_room_clear: None,
        on_damage_hit: None,
        on_player_dodge: None,
    };
    let rc = (api_ref.register_hooks)(handle, &hooks);
    if rc < 0 {
        return rc;
    }

    let talk_hook_msg = match unsafe { patches_talk_hook::install() } {
        Ok(()) => {
            TALK_HOOK_INSTALLED.store(true, Ordering::Release);
            "patches talk hook ok"
        }
        Err(e) => {
            TALK_HOOK_INSTALLED.store(false, Ordering::Release);
            emit_log(format!("patches talk hook skipped: {e}"));
            "patches talk hook skipped"
        }
    };

    match unsafe { damage_hook::install() } {
        Ok(()) => {
            HOOK_INSTALLED.store(true, Ordering::Release);
            emit_log(format!(
                "loaded v1.1.6 Demo (v145 ClassRules + starting random ash + signature before_hp hook + {talk_hook_msg})"
            ));
        }
        Err(e) => {
            HOOK_INSTALLED.store(false, Ordering::Release);
            emit_log(format!("loaded v1.1.6 Demo in safe fallback mode ({talk_hook_msg}): {e}"));
        }
    }

    hud::start();
    debug_panel::start();
    TOWER_OK
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_sdk_id(id: &str) -> bool {
        (2..=64).contains(&id.len())
            && id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-' | b':'))
            && !id.starts_with(['.', '_', '-', ':'])
            && !id.ends_with(['.', '_', '-', ':'])
    }

    #[test]
    fn sdk_ids_and_metadata_match_host_validation() {
        assert!(valid_sdk_id("tyh050828.gambler"));
        assert!(!"tyh050828.gambler".contains(':'));
        for id in [
            "tyh050828.gambler:gambler",
            ID_EVENT_FATE_TABLE,
            KEY_GAMBLER_SEED,
            KEY_STATS_SEED,
            KEY_KIT_SEED,
            KEY_ALL_IN_WIPED,
            KEY_EARNED_SEED,
            KEY_EARNED_RUNES,
            KEY_LAST_EVENT_NODE,
            KEY_PATCHES_FATE_NODE,
            KEY_ASH_SEED,
        ]
        .into_iter()
        .chain(ALL_EMBER_IDS)
        {
            assert!(valid_sdk_id(id), "invalid id: {id}");
            assert!(id.contains(':'), "missing colon in {id}");
        }
        assert_eq!(ALL_EMBER_IDS.len(), 7);
        assert_eq!(BASE_CLASS_VAGABOND, 0);
        assert_eq!(GAMBLER_START_RUNES, 500);
        assert_eq!(std::mem::size_of::<TowerClassRulesV1>(), 21 * 4);
        let rules = gambler_class_rules();
        assert_eq!(rules.flags, TOWER_CLASS_REPLACE_KIT | TOWER_CLASS_DISABLE_BASE_PASSIVE);
        assert!(
            rules
                .weapons
                .iter()
                .chain(&rules.armor)
                .all(|&id| id <= 0x0fff_ffff)
        );
        assert_eq!(STARTING_ITEMS.len(), 2);
        assert!(STARTING_ITEMS.len() <= 2, "host items::give rejects batches > 2");
        assert_eq!(GAMBLER_EXTRA_ARMOR_IDS.len(), 3);
        assert_eq!(GAMBLER_ART_RGBA.len(), 512 * 512 * 4);
        for icon in [
            EMBER_ICON_DOUBLE_COIN,
            EMBER_ICON_HOUSE_CUT,
            EMBER_ICON_LOADED_DICE,
            EMBER_ICON_ALL_IN,
        ] {
            assert_eq!(icon.len(), 160 * 160 * 4);
        }
    }

    #[test]
    fn chip_bonus_and_rune_drops_stay_bounded() {
        assert_eq!(chip_bonus_percent(0), 0);
        assert_eq!(chip_bonus_percent(3_999), 0);
        assert_eq!(chip_bonus_percent(4_000), 2);
        assert_eq!(chip_bonus_percent(40_000), 20);
        assert_eq!(chip_bonus_percent(500_000), 20);
        assert_eq!(hit_rune_gain(0), 0);
        assert_eq!(hit_rune_gain(50), 15);
        assert_eq!(hit_rune_gain(1_000), 120);
        assert_eq!(hit_rune_gain(10_000), 600);
        assert_eq!(house_cut_rune_gain(1_000), 200);
        assert_eq!(house_cut_rune_gain(20_000), 1_000);
    }

    #[test]
    fn dice_pity_and_ember_modifiers_work() {
        let base = DiceConfig::from_flags(0, 0, 0, false);
        assert_eq!(roll_dice_face(0, 9, base, false), (6, 0));
        let sharp = DiceConfig::from_flags(BIT_SHARP_EDGES, 0, 0, false);
        assert_eq!(roll_dice_face(0, 6, sharp, false), (6, 0));
        assert_eq!(dice_multiplier_bps(1, base), 0);
        assert_eq!(dice_multiplier_bps(2, base), 50);
        assert_eq!(dice_multiplier_bps(3, base), 85);
        assert_eq!(dice_multiplier_bps(4, base), 110);
        assert_eq!(dice_multiplier_bps(5, base), 135);
        assert_eq!(dice_multiplier_bps(6, base), 165);
        assert_eq!(dice_multiplier_bps(1, sharp), 40);
        assert_eq!(compute_final_damage(1_000, 0, 20), 0);
        assert_eq!(compute_final_damage(1_000, 165, 0), 1_650);
        assert_eq!(base.hit_rune_chance(), 25);
        assert_eq!(
            DiceConfig::from_flags(BIT_HIGH_ROLLER, 0, 0, true).hit_rune_chance(),
            35
        );

        let all_in_cfg = DiceConfig::from_flags(BIT_ALL_IN, 0, 0, false);
        assert_eq!(dice_multiplier_bps(1, all_in_cfg), 100);
        assert_eq!(dice_multiplier_bps(2, all_in_cfg), 100);
        assert_eq!(dice_multiplier_bps(3, all_in_cfg), 100);
        assert_eq!(dice_multiplier_bps(4, all_in_cfg), 110);
        assert_eq!(dice_multiplier_bps(5, all_in_cfg), 135);
        assert_eq!(dice_multiplier_bps(6, all_in_cfg), 200);

        let stacked = DiceConfig::from_flags(
            BIT_ALL_IN | BIT_HOUSE_CUT | BIT_HIGH_ROLLER,
            30_000,
            0,
            true,
        );
        assert_eq!(dice_multiplier_bps(6, stacked), 245);

        assert_eq!(
            dice_roll_toast(1, 0, Some((-200, 5, false))).0,
            "命运骰子 1 · 哑火 ×0.00 (-200卢恩)"
        );
        assert_eq!(
            dice_roll_toast(1, 0, Some((-200, 5, true))).0,
            "命运骰子 1 · 哑火 ×0.00 (-5%HP)"
        );
        assert_eq!(dice_roll_toast(1, 40, None).0, "命运骰子 1 · ×0.40");
        assert_eq!(dice_roll_toast(2, 50, None).0, "命运骰子 2 · ×0.50");
        assert_eq!(dice_roll_toast(3, 85, None).0, "命运骰子 3 · ×0.85");
        assert_eq!(dice_roll_toast(4, 110, Some((60, 0, false))).0, "命运骰子 4 · ×1.10 (+60卢恩)");
        assert_eq!(dice_roll_toast(5, 135, Some((120, 0, false))).0, "命运骰子 5 · 旺手 ×1.35 (+120卢恩)");
        assert_eq!(dice_roll_toast(6, 165, Some((200, 0, false))).0, "命运骰子 6 · 大成功 ×1.65 (+200卢恩)");

        let loaded = DiceConfig::from_flags(BIT_LOADED_DICE, 0, 0, false);
        for i in 0..100 {
            let (face, _) = roll_dice_face(i * 17, 0, loaded, false);
            assert!((2..=6).contains(&face));
        }
        assert_eq!(roll_dice_face(1, 0, loaded, true), (6, 0));
    }

    #[test]
    fn casino_stakes_pay_runes_or_nonlethal_hp_and_reward_upper_faces() {
        assert_eq!(dice_stake_for_face(1), (-200, 5));
        assert_eq!(dice_stake_for_face(2), (-120, 3));
        assert_eq!(dice_stake_for_face(3), (-60, 2));
        assert_eq!(dice_stake_for_face(4), (60, 0));
        assert_eq!(dice_stake_for_face(5), (120, 0));
        assert_eq!(dice_stake_for_face(6), (200, 0));

        // 卢恩足够时全额扣卢恩、不扣血
        assert_eq!(settle_dice_stake(1_000, 1_000, 1_000, -200, 5), (800, 1_000));
        // 卢恩部分不足时（缺 100/200 = 一半），扣一半比例血量：5% 的一半 -> 25 HP
        assert_eq!(settle_dice_stake(100, 1_000, 1_000, -200, 5), (0, 975));
        // 零卢恩且残血时保底留 1 HP，绝不致死
        assert_eq!(settle_dice_stake(0, 1_000, 20, -200, 5), (0, 1));
        assert_eq!(settle_dice_stake(0, 1_000, 1, -200, 5), (0, 1));
        // 上三点奖励卢恩
        assert_eq!(settle_dice_stake(500, 1_000, 800, 200, 0), (700, 800));
    }

    #[test]
    fn golden_ledger_and_combat_gating_stay_balanced() {
        assert_eq!(golden_ledger_hit_runes(0), 0);
        assert_eq!(golden_ledger_hit_runes(50), 32);
        assert_eq!(golden_ledger_hit_runes(100), 45);
        assert_eq!(golden_ledger_hit_runes(1_000), 142);
        assert_eq!(golden_ledger_hit_runes(2_500), 220);
        assert_eq!(golden_ledger_hit_runes(50_000), 220);

        assert_eq!(golden_ledger_bonus_percent(0), 0);
        assert_eq!(golden_ledger_bonus_percent(10_000), 5);
        assert_eq!(golden_ledger_bonus_percent(20_000), 10);
        assert_eq!(golden_ledger_bonus_percent(50_000), 15);
        assert_eq!(golden_ledger_bonus_percent(80_000), 20);
        assert_eq!(golden_ledger_bonus_percent(120_000), 22);
        assert_eq!(golden_ledger_bonus_percent(180_000), 25);
        assert_eq!(golden_ledger_bonus_percent(9_999_999), 25);

        assert!(!should_settle_combat_runes(false));
        assert!(should_settle_combat_runes(true));
        assert_eq!(event_node_key(12345, 2, 7), "12345:2:7");
    }

    #[test]
    fn double_coin_cut_and_lethal_save_behave_correctly() {
        assert_eq!(double_coin_reduced_damage(1000, 50, 0), None);
        assert_eq!(double_coin_reduced_damage(1000, 49, 0), Some((800, 20)));
        assert_eq!(double_coin_reduced_damage(1000, 49, 69), Some((800, 20)));
        assert_eq!(double_coin_reduced_damage(1000, 49, 70), Some((500, 50)));
        assert_eq!(double_coin_reduced_damage(1000, 49, 89), Some((500, 50)));
        assert_eq!(double_coin_reduced_damage(1000, 49, 90), Some((0, 100)));
        assert_eq!(double_coin_reduced_damage(1000, 49, 99), Some((0, 100)));
    }

    #[test]
    fn starting_ash_pools_and_roll_are_valid() {
        assert_eq!(starting_ash::WEAPON_ASH_POOL.len(), 108);
        assert_eq!(starting_ash::SHIELD_ASH_POOL.len(), 11);
        assert!(!starting_ash::WEAPON_ASH_POOL.contains(&30900));
        assert!(!starting_ash::WEAPON_ASH_POOL.contains(&91169));
        assert!(!starting_ash::SHIELD_ASH_POOL.contains(&30900));
        assert!(!starting_ash::SHIELD_ASH_POOL.contains(&91169));

        assert_eq!(starting_ash::roll_starting_ash(&[], 42, 1), None);
        let w1 = starting_ash::roll_starting_ash(&starting_ash::WEAPON_ASH_POOL, 12345, 0x5745_5041_5348_0001).unwrap();
        let w2 = starting_ash::roll_starting_ash(&starting_ash::WEAPON_ASH_POOL, 12345, 0x5745_5041_5348_0001).unwrap();
        assert_eq!(w1, w2);
        assert!(starting_ash::WEAPON_ASH_POOL.contains(&w1));

        let s1 = starting_ash::roll_starting_ash(&starting_ash::SHIELD_ASH_POOL, 12345, 0x5348_4441_5348_0002).unwrap();
        assert!(starting_ash::SHIELD_ASH_POOL.contains(&s1));
    }

    #[test]
    fn cross_act_transition_preserves_stats_all_in_and_earned_runes() {
        assert!(!is_initial_setup_done(None, 100, false, 1));
        assert!(is_initial_setup_done(None, 200, true, 1));
        assert!(is_initial_setup_done(None, 200, false, 2));
        assert!(is_initial_setup_done(None, 200, true, 2));

        assert!(!is_run_flag_set(None, 100, false));
        assert!(is_run_flag_set(Some(100), 100, false));
        assert!(is_run_flag_set(None, 200, true));

        // 1) Act 1 -> Act 2: seed 变化但为同一局，保留开局属性/装备/战灰/孤注一掷标记与黄金账簿累计收益
        let mut rt = RuntimeState {
            active_seed: Some(111),
            not_gambler_seed: None,
            stats_applied_seed: Some(111),
            kit_granted_seed: Some(111),
            all_in_wiped_seed: Some(111),
            last_room_kind: 3,
            last_node_key: Some((111, 1, 15)),
            last_observed_runes: Some((111, 12_345)),
            total_earned_runes: 55_000,
            persisted_earned_runes: 55_000,
            last_event_node: Some("111:1:4".into()),
            last_patches_fate_node: Some("111:1:6".into()),
            ash_granted_seed: Some(111),
            pending_ash_swap: None,
        };
        assert!(rt.handle_run_start(222, 2, true));
        assert_eq!(rt.active_seed, Some(222));
        assert_eq!(rt.stats_applied_seed, Some(222));
        assert_eq!(rt.kit_granted_seed, Some(222));
        assert_eq!(rt.ash_granted_seed, Some(222));
        assert_eq!(rt.all_in_wiped_seed, Some(222));
        assert_eq!(rt.last_observed_runes, Some((222, 12_345)));
        assert_eq!(rt.total_earned_runes, 55_000);
        assert_eq!(rt.persisted_earned_runes, 55_000);
        assert_eq!(rt.last_room_kind, 0);
        assert_eq!(rt.last_node_key, None);
        assert_eq!(rt.last_event_node.as_deref(), Some("111:1:4"));
        assert_eq!(rt.last_patches_fate_node.as_deref(), Some("111:1:6"));

        // 2) Act 1 联机对齐种子：custom_state 已有持久化标记时也视为同一局
        assert!(rt.handle_run_start(333, 1, true));
        assert_eq!(rt.active_seed, Some(333));
        assert_eq!(rt.stats_applied_seed, Some(333));

        // 3) 全新开局（Act 1 且无持久化状态）：彻底重置
        assert!(!rt.handle_run_start(444, 1, false));
        assert_eq!(rt.active_seed, None);
        assert_eq!(rt.stats_applied_seed, None);
        assert_eq!(rt.kit_granted_seed, None);
        assert_eq!(rt.ash_granted_seed, None);
        assert_eq!(rt.all_in_wiped_seed, None);
        assert_eq!(rt.last_observed_runes, None);
        assert_eq!(rt.total_earned_runes, 0);
        assert_eq!(rt.persisted_earned_runes, 0);
        assert_eq!(rt.last_event_node, None);
        assert_eq!(rt.last_patches_fate_node, None);
    }
}
