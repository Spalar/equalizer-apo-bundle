//! Parse, serialize, and atomically replace Equalizer APO `config.txt`.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

/// Inclusive gain limits in dB.
pub const MIN_DB: f32 = -30.0;
pub const MAX_DB: f32 = 30.0;
/// Inclusive frequency limits in Hz.
pub const MIN_HZ: f32 = 20.0;
pub const MAX_HZ: f32 = 20_000.0;

const MARKER: &str = "# EqApoModern";
const SAVED_PREFIX: &str = "# EqApoSaved ";
static WRITE_LOCK: Mutex<()> = Mutex::new(());

/// ISO 15-band graphic EQ centres.
pub const BAND15_HZ: [f32; 15] = [
    25.0, 40.0, 63.0, 100.0, 160.0, 250.0, 400.0, 630.0, 1000.0, 1600.0, 2500.0, 4000.0, 6300.0,
    10_000.0, 16_000.0,
];

/// ISO 31-band graphic EQ centres.
pub const BAND31_HZ: [f32; 31] = [
    20.0, 25.0, 31.5, 40.0, 50.0, 63.0, 80.0, 100.0, 125.0, 160.0, 200.0, 250.0, 315.0, 400.0,
    500.0, 630.0, 800.0, 1000.0, 1250.0, 1600.0, 2000.0, 2500.0, 3150.0, 4000.0, 5000.0, 6300.0,
    8000.0, 10_000.0, 12_500.0, 16_000.0, 20_000.0,
];

/// Graphic or parametric band layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BandMode {
    Band15,
    Band31,
    Variable,
}

impl BandMode {
    pub fn as_str(self) -> &'static str {
        match self {
            BandMode::Band15 => "Band15",
            BandMode::Band31 => "Band31",
            BandMode::Variable => "Variable",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "Band15" | "15" => Some(BandMode::Band15),
            "Band31" | "31" => Some(BandMode::Band31),
            "Variable" | "variable" => Some(BandMode::Variable),
            _ => None,
        }
    }
}

/// One EQ band.
#[derive(Clone, Debug, PartialEq)]
pub struct Band {
    pub freq: f32,
    pub gain: f32,
    pub q: f32,
}

impl Band {
    pub fn clamped(freq: f32, gain: f32, q: f32) -> Self {
        Self {
            freq: freq.clamp(MIN_HZ, MAX_HZ),
            gain: gain.clamp(MIN_DB, MAX_DB),
            q: if q.is_finite() && q > 0.0 { q } else { 1.41 },
        }
    }
}

/// Managed Equalizer APO configuration.
#[derive(Clone, Debug, PartialEq)]
pub struct EqConfig {
    pub enabled: bool,
    pub preamp: f32,
    pub mode: BandMode,
    pub bands: Vec<Band>,
    pub preset_name: String,
}

impl Default for EqConfig {
    fn default() -> Self {
        Self::flat_15()
    }
}

impl EqConfig {
    /// Flat 15-band default used by a fresh install.
    pub fn flat_15() -> Self {
        Self {
            enabled: true,
            preamp: 0.0,
            mode: BandMode::Band15,
            bands: BAND15_HZ
                .iter()
                .map(|hz| Band::clamped(*hz, 0.0, 1.41))
                .collect(),
            preset_name: "flat".into(),
        }
    }

    /// Clamp every numeric field into the legal range.
    pub fn clamp(&mut self) {
        if !self.preamp.is_finite() {
            self.preamp = 0.0;
        }
        self.preamp = self.preamp.clamp(MIN_DB, MAX_DB);
        for band in &mut self.bands {
            *band = Band::clamped(band.freq, band.gain, band.q);
        }
        if self.preset_name.chars().count() > 64 {
            self.preset_name = self.preset_name.chars().take(64).collect();
        }
        if self.bands.is_empty() {
            match self.mode {
                BandMode::Band15 => {
                    self.bands = BAND15_HZ
                        .iter()
                        .map(|hz| Band::clamped(*hz, 0.0, 1.41))
                        .collect();
                }
                BandMode::Band31 => {
                    self.bands = BAND31_HZ
                        .iter()
                        .map(|hz| Band::clamped(*hz, 0.0, 1.41))
                        .collect();
                }
                BandMode::Variable => {
                    self.bands.push(Band::clamped(1000.0, 0.0, 1.41));
                }
            }
        }
    }

    /// Frequency response in dB at each requested Hz, including preamp.
    pub fn response_curve(&self, freqs: &[f32]) -> Vec<f32> {
        freqs
            .iter()
            .map(|f| {
                let hz = f.clamp(MIN_HZ, MAX_HZ);
                let eq = if !self.enabled {
                    0.0
                } else {
                    interpolate_gain(&self.bands, hz)
                };
                let pre = if self.enabled { self.preamp } else { 0.0 };
                (pre + eq).clamp(MIN_DB * 2.0, MAX_DB * 2.0)
            })
            .collect()
    }
}

fn interpolate_gain(bands: &[Band], hz: f32) -> f32 {
    if bands.is_empty() {
        return 0.0;
    }
    let mut ordered = bands.to_vec();
    ordered.sort_by(|a, b| a.freq.partial_cmp(&b.freq).unwrap_or(std::cmp::Ordering::Equal));
    if hz <= ordered[0].freq {
        return ordered[0].gain;
    }
    if hz >= ordered[ordered.len() - 1].freq {
        return ordered[ordered.len() - 1].gain;
    }
    for pair in ordered.windows(2) {
        if hz >= pair[0].freq && hz <= pair[1].freq {
            let span = (pair[1].freq.ln() - pair[0].freq.ln()).max(1e-6);
            let t = (hz.ln() - pair[0].freq.ln()) / span;
            return pair[0].gain + t * (pair[1].gain - pair[0].gain);
        }
    }
    0.0
}

/// Parse `config.txt`. Empty or corrupt input yields a clamped default.
pub fn parse_config(text: &str) -> EqConfig {
    if text.trim().is_empty() {
        return EqConfig::flat_15();
    }
    let mut cfg = EqConfig::flat_15();
    let mut saved_preamp = None;
    let mut saw_managed = false;
    let mut graphic: Vec<(f32, f32)> = Vec::new();
    let mut filters: Vec<Band> = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if let Some(rest) = line.strip_prefix(MARKER) {
            saw_managed = true;
            parse_marker(rest, &mut cfg);
            continue;
        }
        if let Some(saved) = line.strip_prefix(SAVED_PREFIX) {
            if let Some(rest) = saved.strip_prefix("Preamp:") {
                saved_preamp = parse_db(rest);
            }
            continue;
        }
        if let Some(rest) = strip_prefix_ci(line, "Preamp:") {
            saw_managed = true;
            if let Some(db) = parse_db(rest) {
                cfg.preamp = db;
            }
            continue;
        }
        if let Some(rest) = strip_prefix_ci(line, "GraphicEQ:") {
            saw_managed = true;
            graphic = parse_graphic(rest);
            continue;
        }
        if let Some(band) = parse_filter(line) {
            saw_managed = true;
            filters.push(band);
        }
    }
    if !saw_managed && !looks_like_config(text) {
        return EqConfig::flat_15();
    }
    if !cfg.enabled {
        cfg.preamp = saved_preamp.unwrap_or(cfg.preamp);
        if let Some(bands) = saved_bands(text, cfg.mode) {
            cfg.bands = bands;
            cfg.clamp();
            return cfg;
        }
    }
    if !filters.is_empty() {
        cfg.mode = BandMode::Variable;
        cfg.bands = filters;
    } else if graphic.len() == 31 {
        cfg.mode = BandMode::Band31;
        cfg.bands = graphic
            .into_iter()
            .map(|(f, g)| Band::clamped(f, g, 1.41))
            .collect();
    } else if !graphic.is_empty() {
        cfg.mode = BandMode::Band15;
        cfg.bands = graphic
            .into_iter()
            .map(|(f, g)| Band::clamped(f, g, 1.41))
            .collect();
    } else {
        cfg.bands.clear();
    }
    cfg.clamp();
    cfg
}

/// Restore only complete curves in the format written by serialize_config.
fn saved_bands(text: &str, mode: BandMode) -> Option<Vec<Band>> {
    let mut bands = Vec::new();
    for line in text.lines().filter_map(|l| l.trim().strip_prefix(SAVED_PREFIX)) {
        if let Some(rest) = line.strip_prefix("GraphicEQ:") {
            let count = match mode {
                BandMode::Band15 => BAND15_HZ.len(),
                BandMode::Band31 => BAND31_HZ.len(),
                BandMode::Variable => return None,
            };
            if !bands.is_empty() || rest.split(';').count() != count {
                return None;
            }
            bands = parse_graphic(rest)
                .into_iter()
                .map(|(f, g)| Band::clamped(f, g, 1.41))
                .collect();
            if bands.len() != count {
                return None;
            }
        } else if line.starts_with("Filter:") {
            if mode != BandMode::Variable || bands.len() == 64 {
                return None;
            }
            let mut tokens = line.split_whitespace();
            let mut number = |key| {
                tokens.find(|token| *token == key)?;
                tokens.next()?.parse::<f32>().ok().filter(|v| v.is_finite())
            };
            bands.push(Band::clamped(number("Fc")?, number("Gain")?, number("Q")?));
        }
    }
    (!bands.is_empty()).then_some(bands)
}

fn looks_like_config(text: &str) -> bool {
    text.lines().any(|line| {
        let line = line.trim();
        line.starts_with('#')
            || strip_prefix_ci(line, "Preamp:").is_some()
            || strip_prefix_ci(line, "GraphicEQ:").is_some()
            || strip_prefix_ci(line, "Filter").is_some()
            || strip_prefix_ci(line, "Include:").is_some()
            || strip_prefix_ci(line, "Device:").is_some()
    })
}

fn parse_marker(rest: &str, cfg: &mut EqConfig) {
    for part in rest.split_whitespace() {
        if let Some(v) = part.strip_prefix("enabled=") {
            cfg.enabled = v != "false" && v != "0";
        } else if let Some(v) = part.strip_prefix("mode=") {
            if let Some(mode) = BandMode::parse(v) {
                cfg.mode = mode;
            }
        } else if let Some(v) = part.strip_prefix("preset=") {
            cfg.preset_name = v.replace('_', " ");
        }
    }
}

fn parse_db(rest: &str) -> Option<f32> {
    let token = rest.split_whitespace().next()?;
    token.parse::<f32>().ok().filter(|v| v.is_finite())
}

fn parse_graphic(rest: &str) -> Vec<(f32, f32)> {
    let mut bands = Vec::new();
    for part in rest.split(';') {
        let mut bits = part.split_whitespace();
        let Some(freq) = bits.next().and_then(|v| v.parse::<f32>().ok()) else {
            continue;
        };
        let Some(gain) = bits.next().and_then(|v| v.parse::<f32>().ok()) else {
            continue;
        };
        if freq.is_finite() && gain.is_finite() {
            bands.push((freq, gain));
        }
    }
    bands
}

fn parse_filter(line: &str) -> Option<Band> {
    let lower = line.to_ascii_lowercase();
    if !lower.starts_with("filter") {
        return None;
    }
    let tokens: Vec<&str> = line.split_whitespace().collect();
    let mut freq = None;
    let mut gain = None;
    let mut q = 1.41;
    let mut i = 0;
    while i < tokens.len() {
        match tokens[i].to_ascii_lowercase().as_str() {
            "fc" => {
                freq = tokens.get(i + 1).and_then(|v| v.parse().ok());
                i += 1;
            }
            "gain" => {
                gain = tokens.get(i + 1).and_then(|v| v.parse().ok());
                i += 1;
            }
            "q" => {
                q = tokens.get(i + 1).and_then(|v| v.parse().ok()).unwrap_or(1.41);
                i += 1;
            }
            _ => {}
        }
        i += 1;
    }
    Some(Band::clamped(freq?, gain.unwrap_or(0.0), q))
}

fn strip_prefix_ci<'a>(line: &'a str, prefix: &str) -> Option<&'a str> {
    if let Some(head) = line.get(..prefix.len()) {
        if head.eq_ignore_ascii_case(prefix) {
            return Some(line[prefix.len()..].trim());
        }
    }
    None
}

/// Preset text that cannot split the `# EqApoModern` marker line.
fn marker_preset(name: &str) -> String {
    name.chars()
        .filter(|c| !c.is_control())
        .map(|c| if c.is_whitespace() { '_' } else { c })
        .collect()
}

/// Serialize managed directives and keep unrelated original lines.
pub fn serialize_config(cfg: &EqConfig, original: &str) -> String {
    let mut cfg = cfg.clone();
    cfg.clamp();
    let mut kept = Vec::new();
    for raw in original.lines() {
        let line = raw.trim();
        if line.starts_with(MARKER)
            || line.starts_with(SAVED_PREFIX)
            || strip_prefix_ci(line, "Filter:").is_some()
            || strip_prefix_ci(line, "Preamp:").is_some()
            || strip_prefix_ci(line, "GraphicEQ:").is_some()
            || parse_filter(line).is_some()
        {
            continue;
        }
        kept.push(raw.to_string());
    }
    let mut out = String::new();
    out.push_str(&format!(
        "{MARKER} enabled={} mode={} preset={}\n",
        cfg.enabled,
        cfg.mode.as_str(),
        marker_preset(&cfg.preset_name)
    ));
    let prefix = if cfg.enabled {
        ""
    } else {
        out.push_str("Preamp: 0.0 dB\n");
        SAVED_PREFIX
    };
    out.push_str(&format!("{prefix}Preamp: {:.1} dB\n", cfg.preamp));
    match cfg.mode {
        BandMode::Variable => {
            for band in &cfg.bands {
                out.push_str(&format!(
                    "{prefix}Filter: ON PK Fc {:.1} Hz Gain {:.1} dB Q {:.2}\n",
                    band.freq, band.gain, band.q
                ));
            }
        }
        BandMode::Band15 | BandMode::Band31 => {
            let parts: Vec<String> = cfg
                .bands
                .iter()
                .map(|b| format!("{:.1} {:.1}", b.freq, b.gain))
                .collect();
            out.push_str(prefix);
            out.push_str("GraphicEQ: ");
            out.push_str(&parts.join("; "));
            out.push('\n');
        }
    }
    for line in kept {
        out.push_str(&line);
        out.push('\n');
    }
    out
}

/// Atomically write `config.txt`. Original bytes are saved first; failure keeps them.
pub fn atomic_write_config(path: &Path, cfg: &EqConfig, backup_dir: &Path) -> io::Result<u128> {
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let started = Instant::now();
    let original = fs::read(path).unwrap_or_default();
    fs::create_dir_all(backup_dir)?;
    let backup = backup_dir.join("config.txt.bak");
    fs::write(&backup, &original)?;
    let original_text = String::from_utf8_lossy(&original);
    let next = serialize_config(cfg, &original_text);
    let tmp = tmp_path(path);
    {
        let mut file = File::create(&tmp)?;
        file.write_all(next.as_bytes())?;
        file.sync_all()?;
    }
    replace_file(&tmp, path, &original)?;
    Ok(started.elapsed().as_millis())
}

/// Replace `path` with `tmp`. Windows cannot rename over an existing file.
fn replace_file(tmp: &Path, path: &Path, original: &[u8]) -> io::Result<()> {
    if path.exists() {
        fs::remove_file(path)?;
    }
    if let Err(err) = fs::rename(tmp, path) {
        let _ = fs::remove_file(tmp);
        let _ = fs::write(path, original);
        return Err(err);
    }
    Ok(())
}

fn tmp_path(path: &Path) -> PathBuf {
    let mut tmp = path.as_os_str().to_os_string();
    tmp.push(".tmp");
    PathBuf::from(tmp)
}

/// Restore previously saved config bytes. Failure leaves the current file.
pub fn restore_config_bytes(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let original = fs::read(path).unwrap_or_default();
    let tmp = tmp_path(path);
    fs::write(&tmp, bytes)?;
    replace_file(&tmp, path, &original)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_empty_and_corrupt_returns_default() {
        assert_eq!(parse_config(""), EqConfig::flat_15());
        assert_eq!(parse_config("@@@not a config@@@"), EqConfig::flat_15());
    }

    #[test]
    fn parse_clamps_out_of_range_gains() {
        let cfg = parse_config("Preamp: 45 dB\nGraphicEQ: 25 40; 40 -40\n");
        assert_eq!(cfg.preamp, 30.0);
        assert_eq!(cfg.bands[0].gain, 30.0);
        assert_eq!(cfg.bands[1].gain, -30.0);
    }

    #[test]
    fn parse_and_serialize_keep_japanese_comment() {
        let original = "# 日本語コメント\nPreamp: -2.0 dB\nGraphicEQ: 25.0 0.0\n";
        let cfg = parse_config(original);
        assert_eq!(cfg.preamp, -2.0);
        let text = serialize_config(&cfg, original);
        assert!(text.contains("# 日本語コメント"));
    }

    #[test]
    fn atomic_write_replaces_existing_config() {
        let dir = std::env::temp_dir().join(format!(
            "eqapo-cfg-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.txt");
        fs::write(&path, b"Preamp: 0.0 dB\n").unwrap();
        let mut cfg = EqConfig::flat_15();
        cfg.preamp = -3.0;
        atomic_write_config(&path, &cfg, &dir).unwrap();
        cfg.preamp = -6.0;
        atomic_write_config(&path, &cfg, &dir).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("Preamp: -6.0 dB"), "{text}");
        restore_config_bytes(&path, b"restored\n").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"restored\n");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn serialize_keeps_marker_on_one_line() {
        let mut cfg = EqConfig::flat_15();
        cfg.enabled = false;
        cfg.preset_name = "Bass\nInclude:evil.txt\t".into();
        let text = serialize_config(&cfg, "");
        let marker = text.lines().next().unwrap();
        assert!(marker.starts_with("# EqApoModern"), "{text}");
        assert!(!marker.chars().any(char::is_control), "{marker}");
        assert!(
            !text.lines().any(|line| line.starts_with("Include:")),
            "{text}"
        );
        assert_eq!(
            text.lines()
                .filter(|line| line.starts_with("# EqApoModern"))
                .count(),
            1
        );
    }

    #[test]
    fn bypass_preserves_active_precision_and_unrelated_lines() {
        let original = "Include: custom.txt\n# 日本語コメント\n";
        for mode in [BandMode::Band15, BandMode::Band31, BandMode::Variable] {
            let mut cfg = EqConfig {
                mode,
                preamp: -4.5,
                preset_name: "Room_A".into(),
                bands: vec![],
                enabled: true,
            };
            cfg.clamp();
            if mode == BandMode::Variable {
                cfg.bands.push(Band::clamped(3456.7, -2.34, 3.456));
            }
            cfg.bands[0].gain = 2.36;
            cfg.bands[0].q = 2.347;
            cfg.bands[1].gain = -45.0;
            let active = serialize_config(&cfg, original);
            let mut expected = parse_config(&active);
            assert!(expected.enabled);
            assert_eq!(expected.mode, mode);
            assert_eq!(expected.preamp, -4.5);
            assert_eq!(expected.preset_name, "Room A");
            assert_eq!(expected.bands[0].gain, 2.4);
            assert_eq!(expected.bands[1].gain, MIN_DB);
            assert_eq!(expected.bands[0].q, if mode == BandMode::Variable { 2.35 } else { 1.41 });
            expected.enabled = false;
            cfg.enabled = false;
            let text = serialize_config(&cfg, &format!("{active}Filter: OFF\n"));
            let directives: Vec<_> = text.lines().filter(|l| !l.starts_with('#')).collect();
            assert_eq!(directives, ["Preamp: 0.0 dB", "Include: custom.txt"]);
            assert!(text.ends_with(original));
            assert_eq!(text.matches("# EqApoModern").count(), 1);
            assert_eq!(parse_config(&text), expected);
            for line in active.lines().skip(1).take_while(|l| !l.starts_with("Include:")) {
                assert!(text.lines().any(|l| l.strip_prefix("# EqApoSaved ") == Some(line)));
            }
            assert_eq!(serialize_config(&expected, &text), text);
            expected.enabled = true;
            assert_eq!(serialize_config(&expected, &text), active);
        }
    }

    #[test]
    fn legacy_bypass_defaults_to_declared_mode() {
        for (mode, count) in [(BandMode::Band15, 15), (BandMode::Band31, 31), (BandMode::Variable, 1)] {
            let cfg = parse_config(&format!(
                "# EqApoModern enabled=false mode={} preset=flat\nPreamp: 0.0 dB\n", mode.as_str()
            ));
            assert!(!cfg.enabled);
            assert_eq!(cfg.mode, mode);
            assert_eq!(cfg.bands.len(), count);
            assert!(cfg.bands.iter().all(|band| band.gain == 0.0));
        }
    }

    #[test]
    fn bypass_saved_preamp_only_overrides_disabled_files() {
        let lines = "# EqApoSaved Preamp: -42 dB\nPreamp: 0.0 dB";
        assert_eq!(parse_config(lines).preamp, 0.0);
        let disabled = "# EqApoModern enabled=false\n";
        assert_eq!(parse_config(&format!("{disabled}{lines}")).preamp, MIN_DB);
        assert_eq!(parse_config(&format!("{disabled}Preamp: 0.0 dB")), EqConfig {
            enabled: false, ..EqConfig::flat_15()
        });
    }

    #[test]
    fn bypass_rejects_incomplete_or_oversized_saved_curves() {
        for (mode, count) in [("Band31", 30), ("Band31", 15), ("Band15", 16), ("Band15", 14)] {
            let base = format!("# EqApoModern enabled=false mode={mode}\n");
            let pairs = vec!["100 3"; count].join("; ");
            assert_eq!(parse_config(&format!("{base}# EqApoSaved GraphicEQ: {pairs}")), parse_config(&base));
        }
        let base = "# EqApoModern enabled=false mode=Variable\n";
        let filter = "# EqApoSaved Filter: ON PK Fc 100 Hz Gain 3 dB Q 2.00\n";
        assert_eq!(parse_config(&format!("{base}{}", filter.repeat(64))).bands.len(), 64);
        for bad in [filter.repeat(64), filter.replace("100", "NaN"), filter.replace("3", "NaN"),
                    filter.replace("100", "inf"), filter.replace("3", "-inf"), filter.replace("3", "bad")] {
            let text = format!("{base}{filter}{bad}");
            let mut cfg = parse_config(&text);
            assert_eq!(cfg, parse_config(base));
            cfg.enabled = true;
            let active = serialize_config(&cfg, &text);
            assert!(!active.contains("NaN") && !active.contains("inf"));
        }
    }

    #[test]
    fn bypass_preset_cannot_inject_marker_fields() {
        for mode in [BandMode::Band15, BandMode::Band31] {
            for field in ["enabled=true", "mode=Variable"] {
                let mut cfg = EqConfig {
                    enabled: false,
                    mode,
                    bands: vec![],
                    preset_name: format!("room\u{00a0}{field}"),
                    ..EqConfig::flat_15()
                };
                cfg.clamp();
                cfg.bands[0].gain = 5.0;
                let text = serialize_config(&cfg, "Include: custom.txt\n");
                let active: Vec<_> = text.lines().filter(|l| !l.starts_with('#')).collect();
                assert_eq!(active, ["Preamp: 0.0 dB", "Include: custom.txt"]);
                assert_eq!(text.matches("# EqApoModern").count(), 1);
                assert!(text.lines().next().unwrap().ends_with(&format!("preset=room_{field}")));
                cfg.preset_name = format!("room {field}");
                assert_eq!(parse_config(&text), cfg);
            }
        }
        assert_eq!(marker_preset("a\u{2003}b\u{2028}c\t\n"), "a_b_c");
    }
}
