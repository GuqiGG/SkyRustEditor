//! Plays the installed Steam banks directly. Neither the DLLs nor audio are embedded.
use anyhow::{Context, Result, anyhow, bail, ensure};
use libloading::os::windows::Library;
use sky_formats::tgcl::Tgcl;
use std::{
    ffi::{CString, c_char, c_void}, fs, path::{Path, PathBuf}, ptr::null_mut,
    sync::mpsc::{self, RecvTimeoutError, Sender}, thread, time::Duration,
};

const AUDIO: &str = "Data/Audio/Fmod/fmodswitch";
const MASTER: &str = "initial/Data/Audio/Fmod/fmodswitch/MasterBank.bank";
const STRINGS: &str = "initial/Data/Audio/Fmod/fmodswitch/MasterBankGold.strings.bank";
const BANK_SUFFIXES: [&str; 3] = [".bank", ".assets.bank", ".streams.bank"];
const STOPPED: i32 = 2;
const STOP_IMMEDIATE: i32 = 1;
const UPDATE_INTERVAL: Duration = Duration::from_millis(20);

type Handle = *mut c_void;
type Guid = [u32; 4]; // 16-byte Windows FMOD_GUID, aligned to 4 bytes.

macro_rules! studio_api {
    ($($name:ident($($arg:ty),*);)+) => {
        #[allow(non_snake_case)]
        struct StudioApi {
            $( $name: unsafe extern "system" fn($($arg),*) -> i32, )+
            // Studio must be unloaded before Core.
            _studio: Library,
            _core: Library,
        }

        impl StudioApi {
            fn load(game: &Path) -> Result<Self> {
                // Restrict dependencies to the game's DLL directory and Windows system directories.
                let flags = 0x00000100 | 0x00000800;
                // SAFETY: Callers supply the registered local Steam installation, not an IPC path.
                let core = unsafe { Library::load_with_flags(game.join("fmod.dll"), flags) }
                    .context("无法加载 Steam FMOD 音频库")?;
                let studio = unsafe { Library::load_with_flags(game.join("fmodstudio.dll"), flags) }
                    .context("无法加载 Steam FMOD Studio 音频库")?;
                // SAFETY: These signatures are the Windows FMOD Studio 2.02 C ABI. The
                // libraries remain owned by the system until after FMOD releases its handles.
                Ok(unsafe { Self {
                    $( $name: *studio.get(concat!("FMOD_Studio_", stringify!($name), "\0").as_bytes())?, )+
                    _studio: studio, _core: core,
                } })
            }
        }
    }
}

studio_api! {
    System_Create(*mut Handle, u32);
    System_Initialize(Handle, i32, u32, u32, Handle);
    System_LoadBankFile(Handle, *const c_char, u32, *mut Handle);
    System_GetEventByID(Handle, *const Guid, *mut Handle);
    System_Update(Handle);
    System_Release(Handle);
    Bank_Unload(Handle);
    EventDescription_CreateInstance(Handle, *mut Handle);
    EventInstance_Start(Handle);
    EventInstance_Stop(Handle, i32);
    EventInstance_Release(Handle);
    EventInstance_GetPlaybackState(Handle, *mut i32);
    EventInstance_SetPaused(Handle, i32);
    EventInstance_SetVolume(Handle, f32);
}

macro_rules! fmod {
    ($api:expr, $name:ident($($arg:expr),* $(,)?)) => {{
        // SAFETY: Arguments are handles owned by this thread's active system, or C ABI
        // values/out-pointers to initialized Rust storage that lives through the call.
        let result = unsafe { ($api.$name)($($arg),*) };
        if result == 0 { Ok(()) } else { Err(anyhow!("FMOD {} ({result})", stringify!($name))) }
    }};
}

#[derive(Debug)]
pub struct Request {
    pub id: u32,
    level: String,
    gain: f32,
    paused: bool,
}

impl Request {
    pub fn parse(payload: &str) -> Option<Self> {
        let mut fields = payload.split('\n');
        let id = fields.next()?.parse().ok()?;
        let level = fields.next()?;
        let volume: u8 = fields.next()?.parse().ok()?;
        let muted = flag(fields.next()?)?;
        let paused = flag(fields.next()?)?;
        if fields.next().is_some() || volume > 100 || level.len() > 100
            || !level.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
        {
            return None;
        }
        Some(Self { id, level: level.into(), gain: if muted { 0.0 } else { f32::from(volume) / 100.0 }, paused })
    }
}

fn flag(text: &str) -> Option<bool> {
    match text { "0" => Some(false), "1" => Some(true), _ => None }
}

pub struct Worker {
    tx: Option<Sender<(PathBuf, Request)>>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Worker {
    pub fn start(report: impl Fn(u32, Result<Option<String>>) + Send + 'static) -> Result<Self> {
        let (tx, rx) = mpsc::channel::<(PathBuf, Request)>();
        let thread = thread::Builder::new().name("sky-music".into()).spawn(move || {
            let (mut engine, mut active_level, mut request_id) = (None, String::new(), 0);
            loop {
                let next = if engine.as_ref().is_some_and(|e: &Engine| !e.instance.is_null()) {
                    rx.recv_timeout(UPDATE_INTERVAL)
                } else {
                    rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
                };
                match next {
                    Ok((mut assets, mut request)) => {
                        // Slider and scene changes can arrive while banks are loading.
                        for (latest_assets, latest_request) in rx.try_iter() {
                            assets = latest_assets;
                            request = latest_request;
                        }
                        request_id = request.id;
                        let result = apply(&mut engine, &mut active_level, &assets, &request);
                        if result.is_err() {
                            active_level.clear();
                            if let Some(engine) = &mut engine { engine.clear_scene(); }
                        }
                        report(request_id, result);
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break,
                }
                // A busy IPC queue must not starve FMOD's updates.
                if let Some(engine) = &mut engine {
                    if !engine.instance.is_null() {
                        if let Err(error) = engine.tick() {
                            engine.clear_scene();
                            active_level.clear();
                            report(request_id, Err(error));
                        }
                    }
                }
            }
        })?;
        Ok(Self { tx: Some(tx), thread: Some(thread) })
    }

    pub fn send(&self, assets: PathBuf, request: Request) -> Result<()> {
        self.tx.as_ref().context("音乐服务尚未启动")?.send((assets, request))
            .map_err(|_| anyhow!("音乐服务已经退出"))
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        drop(self.tx.take());
        if let Some(thread) = self.thread.take() { let _ = thread.join(); }
    }
}

fn apply(engine: &mut Option<Engine>, active: &mut String, assets: &Path, request: &Request) -> Result<Option<String>> {
    if request.level.is_empty() {
        // Drop banks and the playback device when leaving the editor.
        *engine = None;
        active.clear();
        return Ok(None);
    }
    if engine.as_ref().is_none_or(|e| e.assets != assets) {
        *engine = None;
        active.clear();
        // Only load executables from a discovered Steam library. IPC controls a level name only.
        let selected = fs::canonicalize(assets).ok().filter(|_| !assets.as_os_str().is_empty());
        let game = super::steam_libraries().into_iter()
            .map(|lib| lib.join("steamapps/common").join(super::GAME_DIR))
            .find(|dir| selected.is_some() && fs::canonicalize(dir.join("data/assets")).ok() == selected)
            .context("原版音乐需要使用本机 Steam 库中的光遇完整安装")?;
        *engine = Some(Engine::open(assets, &game)?);
    }
    let engine = engine.as_mut().unwrap();
    if *active != request.level {
        engine.clear_scene();
        if let Some(cue) = engine.select(&request.level)? {
            engine.start(cue, request)?;
        }
        active.clone_from(&request.level);
    } else {
        engine.controls(request)?;
    }
    Ok(engine.cue.clone())
}

struct Cue {
    name: String,
    guid: Guid,
    bank: PathBuf,
}

struct Engine {
    api: StudioApi,
    system: Handle,
    assets: PathBuf,
    index: Vec<(String, Guid)>,
    banks: Vec<(PathBuf, Vec<u8>)>,
    scene_banks: Vec<Handle>,
    instance: Handle,
    cue: Option<String>,
    paused: bool,
}

impl Engine {
    fn open(assets: &Path, game: &Path) -> Result<Self> {
        let strings = fs::read_to_string(assets.join(STRINGS)).context("找不到 Steam 原版音乐事件索引")?;
        let index: Vec<_> = strings.lines().filter_map(|line| {
            let (path, id) = line.split_once(',')?;
            path.starts_with("event:/music/parameterized/").then_some((path.to_string(), parse_guid(id)?))
        }).collect();
        ensure!(!index.is_empty(), "Steam 音乐事件索引格式不受支持");
        let mut banks = Vec::new();
        for region in fs::read_dir(assets)?.flatten() {
            let Ok(entries) = fs::read_dir(region.path().join(AUDIO)) else { continue };
            for entry in entries.flatten() {
                let name = entry.file_name();
                let name = name.to_string_lossy().to_ascii_lowercase();
                if (name.starts_with("music_") || name.contains("skymusic")) && name.ends_with(".bank")
                    && !BANK_SUFFIXES[1..].iter().any(|suffix| name.ends_with(suffix))
                    && !name.ends_with(".strings.bank")
                {
                    let path = entry.path();
                    if let Ok(bytes) = fs::read(&path) { banks.push((path, bytes)); }
                }
            }
        }
        banks.sort_by(|a, b| a.0.cmp(&b.0));
        ensure!(!banks.is_empty(), "找不到 Steam 原版音乐音频库");
        let api = StudioApi::load(game)?;
        let mut system = null_mut();
        // Studio ABI 2.02, as shipped by the supported Steam PC installation (2.02.22).
        fmod!(api, System_Create(&mut system, 0x0002_0200))?;
        let engine = Self { api, system, assets: assets.into(), index, banks, scene_banks: Vec::new(),
            instance: null_mut(), cue: None, paused: false };
        fmod!(engine.api, System_Initialize(engine.system, 128, 0, 0, null_mut()))
            .context("无法初始化音频输出设备")?;
        for path in bank_files(&assets.join(MASTER)) {
            engine.load_bank(&path)?;
        }
        Ok(engine)
    }

    fn select(&self, level: &str) -> Result<Option<Cue>> {
        let Some((region, objects)) = find_level(&self.assets, level)? else { return Ok(None) };
        let map = Tgcl::parse(&fs::read(objects)?).context("无法读取原版地图音乐对象")?;
        let mut names = Vec::new();
        for object in map.objects_of("PlayMusic") {
            if object.pod("foreground") == Some(&[1]) { continue; }
            let Some(name) = object.str("music").filter(|n| !n.is_empty() && !n.eq_ignore_ascii_case("null")) else { continue };
            let priority = if object.pod("autoStart") == Some(&[1]) { 0 }
                else if preferred(level).is_some_and(|cue| cue.eq_ignore_ascii_case(name)) { 1 }
                else { 2 };
            names.push((priority, name));
        }
        // This game cue belongs to the Nintendo Home variant. Use it as the editor's
        // Home preview because modern CandleSpace has no authored startup cue.
        if level.eq_ignore_ascii_case("CandleSpace") { names.push((1, "nincandlespace")); }
        names.sort_by_key(|&(priority, _)| priority);
        for (_, name) in names.iter().copied() {
            for (event, guid) in self.index.iter().filter(|(event, _)| {
                event.rsplit('/').next().is_some_and(|leaf| leaf.eq_ignore_ascii_case(name))
            }) {
                let bytes = guid.iter().flat_map(|word| word.to_le_bytes()).collect::<Vec<_>>();
                let bank = self.banks.iter().filter(|(_, bank)| bank.windows(16).any(|window| window == bytes))
                    .find(|(path, _)| path.strip_prefix(self.assets.join(&region)).is_ok())
                    .or_else(|| self.banks.iter().find(|(_, bank)| bank.windows(16).any(|window| window == bytes)));
                if let Some((bank, _)) = bank {
                    return Ok(Some(Cue { name: event.rsplit('/').next().unwrap_or(name).into(), guid: *guid, bank: bank.clone() }));
                }
            }
        }
        if !names.is_empty() { bail!("本机音乐库缺少此场景的原版事件") }
        Ok(None)
    }

    fn load_bank(&self, path: &Path) -> Result<Handle> {
        let file = CString::new(path.to_str().context("音频库路径无法编码为 UTF-8")?)?;
        let mut bank = null_mut();
        fmod!(self.api, System_LoadBankFile(self.system, file.as_ptr(), 0, &mut bank))
            .with_context(|| format!("无法打开原版音频库 {}", path.file_name().unwrap_or_default().to_string_lossy()))?;
        Ok(bank)
    }

    fn start(&mut self, cue: Cue, request: &Request) -> Result<()> {
        for path in bank_files(&cue.bank) {
            let handle = self.load_bank(&path)?;
            self.scene_banks.push(handle);
        }
        let mut description = null_mut();
        fmod!(self.api, System_GetEventByID(self.system, &cue.guid, &mut description))?;
        fmod!(self.api, EventDescription_CreateInstance(description, &mut self.instance))?;
        self.controls(request)?;
        fmod!(self.api, EventInstance_Start(self.instance))?;
        fmod!(self.api, System_Update(self.system))?;
        self.cue = Some(cue.name);
        Ok(())
    }

    fn controls(&mut self, request: &Request) -> Result<()> {
        self.paused = request.paused;
        if !self.instance.is_null() {
            fmod!(self.api, EventInstance_SetVolume(self.instance, request.gain))?;
            fmod!(self.api, EventInstance_SetPaused(self.instance, i32::from(request.paused)))?;
        }
        Ok(())
    }

    fn tick(&self) -> Result<()> {
        fmod!(self.api, System_Update(self.system))?;
        if self.paused { return Ok(()); }
        let mut state = 0;
        fmod!(self.api, EventInstance_GetPlaybackState(self.instance, &mut state))?;
        if state == STOPPED { fmod!(self.api, EventInstance_Start(self.instance))?; }
        Ok(())
    }

    fn clear_scene(&mut self) {
        if !self.instance.is_null() {
            let _ = fmod!(self.api, EventInstance_Stop(self.instance, STOP_IMMEDIATE));
            let _ = fmod!(self.api, EventInstance_Release(self.instance));
            self.instance = null_mut();
        }
        for bank in self.scene_banks.drain(..).rev() {
            let _ = fmod!(self.api, Bank_Unload(bank));
        }
        let _ = fmod!(self.api, System_Update(self.system));
        self.cue = None;
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.clear_scene();
        let _ = fmod!(self.api, System_Release(self.system));
    }
}

fn bank_files(main: &Path) -> impl Iterator<Item = PathBuf> + '_ {
    BANK_SUFFIXES.iter().enumerate().filter_map(move |(i, suffix)| {
        let file = main.with_file_name(format!("{}{suffix}", main.file_stem()?.to_str()?));
        (i == 0 || file.is_file()).then_some(file)
    })
}

fn find_level(assets: &Path, level: &str) -> Result<Option<(String, PathBuf)>> {
    for region in fs::read_dir(assets)?.flatten() {
        let Some(name) = region.file_name().into_string().ok() else { continue };
        let path = region.path().join("Data/Levels").join(level).join("Objects.level.bin");
        if path.is_file() { return Ok(Some((name, path))); }
    }
    Ok(None)
}

// Pick representative authored cues for maps with many story/season trigger objects.
fn preferred(level: &str) -> Option<&'static str> {
    Some(match level.to_ascii_lowercase().as_str() {
        "dawn" => "newerdawn1",
        "mainstreet" => "paintingMainStreet",
        "prairie_butterflyfields" => "grassland",
        "prairie_village" => "explore4_pre",
        "sunset" => "sunsetintro",
        "dusk" => "duskstart3",
        "night" => "elevator",
        "storm" => "storm",
        _ => return None,
    })
}

fn parse_guid(text: &str) -> Option<Guid> {
    let text = text.trim().trim_matches(['{', '}']);
    let [head, mid, short, tail, end]: [&str; 5] = text.split('-').collect::<Vec<_>>().try_into().ok()?;
    if [head.len(), mid.len(), short.len(), tail.len(), end.len()] != [8, 4, 4, 4, 12] { return None; }
    let hex = |s| u32::from_str_radix(s, 16).ok();
    let high = u16::from_str_radix(tail, 16).ok()?.to_be_bytes();
    let low = u64::from_str_radix(end, 16).ok()?.to_be_bytes();
    Some([hex(head)?, hex(mid)? | hex(short)? << 16,
        u32::from_le_bytes([high[0], high[1], low[2], low[3]]),
        u32::from_le_bytes(low[4..].try_into().ok()?)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fm_guid_matches_windows_layout() {
        let guid = parse_guid(" {12345678-90ab-cdef-0123-456789abcdef}").unwrap();
        assert_eq!(guid, [0x12345678, 0xcdef90ab, 0x67452301, 0xefcdab89]);
        assert!(parse_guid("not-a-guid").is_none());
    }

    #[test]
    #[ignore = "requires the local Steam installation and an audio output device"]
    fn installed_steam_music_outputs_audio_and_switches_scenes() -> Result<()> {
        #[repr(C)]
        struct Meter {
            samples: i32,
            peak: [f32; 32],
            rms: [f32; 32],
            channels: i16,
        }

        let assets = super::super::locate_assets().context("no local Steam installation")?;
        let mut engine = None;
        let mut active = String::new();
        let request = |id, level, volume, muted, paused| {
            Request::parse(&format!("{id}\n{level}\n{volume}\n{muted}\n{paused}")).unwrap()
        };
        let set = |engine: &mut Option<Engine>, active: &mut String, request| {
            apply(engine, active, &assets, &request)
        };
        assert_eq!(set(&mut engine, &mut active, request(1, "CandleSpace", 35, 0, 0))?.as_deref(), Some("nincandlespace"));

        let meter = |engine: &Engine, expect_playing: bool| -> Result<f32> {
            type Get = unsafe extern "system" fn(Handle, *mut Handle) -> i32;
            let mut core = null_mut();
            let mut group = null_mut();
            let mut dsp = null_mut();
            // SAFETY: Same live FMOD system used by the playback thread; the DSP
            // metering buffers below match FMOD_DSP_METERING_INFO for ABI 2.02.
            let peak = unsafe {
                let get_core = engine.api._studio.get::<Get>(b"FMOD_Studio_System_GetCoreSystem\0")?;
                let get_group = engine.api._core.get::<Get>(b"FMOD_System_GetMasterChannelGroup\0")?;
                let get_dsp = engine.api._core.get::<unsafe extern "system" fn(Handle, i32, *mut Handle) -> i32>(b"FMOD_ChannelGroup_GetDSP\0")?;
                let enable = engine.api._core.get::<unsafe extern "system" fn(Handle, i32, i32) -> i32>(b"FMOD_DSP_SetMeteringEnabled\0")?;
                let measure = engine.api._core.get::<unsafe extern "system" fn(Handle, *mut Meter, *mut Meter) -> i32>(b"FMOD_DSP_GetMeteringInfo\0")?;
                assert_eq!(get_core(engine.system, &mut core), 0);
                assert_eq!(get_group(core, &mut group), 0);
                assert_eq!(get_dsp(group, 0, &mut dsp), 0);
                assert_eq!(enable(dsp, 0, 1), 0);
                let mut peak: f32 = 0.0;
                let mut playing = false;
                for i in 0..85 {
                    engine.tick()?;
                    thread::sleep(UPDATE_INTERVAL);
                    let mut output = Meter { samples: 0, peak: [0.0; 32], rms: [0.0; 32], channels: 0 };
                    assert_eq!(measure(dsp, null_mut(), &mut output), 0);
                    if i > 12 {
                        for level in output.peak { peak = peak.max(level); }
                    }
                    let mut state = -1;
                    assert_eq!((engine.api.EventInstance_GetPlaybackState)(engine.instance, &mut state), 0);
                    playing |= state == 0;
                }
                if expect_playing { assert!(playing); }
                peak
            };
            Ok(peak)
        };
        let home = meter(engine.as_ref().unwrap(), true)?;
        set(&mut engine, &mut active, request(2, "CandleSpace", 35, 1, 0))?;
        let muted = meter(engine.as_ref().unwrap(), true)?;
        set(&mut engine, &mut active, request(3, "CandleSpace", 35, 0, 1))?;
        let paused = meter(engine.as_ref().unwrap(), false)?;
        assert_eq!(set(&mut engine, &mut active, request(4, "Rain", 40, 0, 0))?.as_deref(), Some("explore3"));
        let rain = meter(engine.as_ref().unwrap(), true)?;
        println!("Peak amplitude: home={home}, muted={muted}, paused={paused}, rain={rain}");
        assert!(home > 0.001 && rain > 0.001);
        assert!(muted < 0.0001 && paused < 0.0001);
        set(&mut engine, &mut active, request(5, "", 40, 0, 0))?;
        assert!(engine.is_none());
        Ok(())
    }

    #[test]
    fn music_ipc_rejects_paths_and_invalid_controls() {
        assert!(Request::parse("1\n../Dawn\n25\n0\n0").is_none());
        assert!(Request::parse("1\nDawn\n101\n0\n0").is_none());
        assert!(Request::parse("1\nDawn\n25\n0\n2").is_none());
        assert_eq!(Request::parse("1\nDawn\n25\n0\n0").unwrap().gain, 0.25);
        assert_eq!(Request::parse("2\nDawn\n25\n1\n1").unwrap().gain, 0.0);
        assert!(Request::parse("3\n\n25\n1\n1").unwrap().level.is_empty());
    }
}
