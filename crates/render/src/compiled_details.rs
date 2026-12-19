use std::{
    collections::{BTreeMap, HashSet},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};

use glam::{DQuat, DVec3, EulerRot, Vec3};
use source_formats::{
    bsp::{
        AuthoredLightStyles, DetailProp, DetailPropLighting, DetailProps, DetailSprite, RgbExp32,
        SettledDetailLights,
    },
    gamefs::GameFs,
};

use crate::{
    MaterialLibrary, SceneMesh,
    models::Instance,
    scene::{Batch, LineVertex, Vertex},
};

mod model_facing;
mod sway;

pub(crate) use model_facing::{ModelWireRange, ModelWires, draw_sort_position};
pub use sway::{ShapeAvoidance, SwaySettings};

pub const MAX_VERTICES: usize = 262_144;
pub const MAX_INDICES: usize = 786_432;
pub const MAX_BYTES: usize = 32 * 1024 * 1024;
const FULL_BILLBOARD_TAG: f32 = -2.5;
const VERTICAL_BILLBOARD_TAG: f32 = -3.5;
const FAST_BILLBOARD_TAG: f32 = -4.5;
const CARD_WIRE_EDGES: [(usize, usize); 4] = [(0, 1), (1, 2), (2, 3), (3, 0)];
pub const BAKED_LIGHTING_RECEIVER: u32 = 2;
pub const BAKED_RADIANCE_RECEIVER: u32 = 3;
pub const LIGHTING_RECEIVER_KIND_BITS: u32 = 4;
pub const LIGHTING_RECEIVER_KIND_MASK: u32 = (1 << LIGHTING_RECEIVER_KIND_BITS) - 1;
pub const MAX_HDR_TABLE_BYTES: usize =
    source_formats::bsp::MAX_DETAIL_PROPS * size_of::<[f32; 4]>();
pub const MAX_HDR_DRAW_METADATA_BYTES: usize =
    source_formats::bsp::MAX_DETAIL_PROPS * size_of::<u32>();
pub const MAX_HDR_TABLE_CPU_BYTES: usize = MAX_HDR_TABLE_BYTES
    + source_formats::bsp::MAX_DETAIL_PROPS * size_of::<HdrRadianceRecord>()
    + size_of::<HdrRadiance>()
    + 2 * size_of::<usize>();
pub const MAX_HDR_RETAINED_CPU_BYTES: usize = 4 * MAX_HDR_TABLE_CPU_BYTES;
const HDR_SCENE_METADATA_BYTES: usize = size_of::<(
    Option<Arc<HdrRadiance>>,
    Vec<u32>,
    Option<HdrRadianceTableIssue>,
)>();
static HDR_RETAINED_CPU_BYTES: AtomicUsize = AtomicUsize::new(0);
pub const MIN_EXPOSURE_EV: f64 = -8.0;
pub const MAX_EXPOSURE_EV: f64 = 8.0;
pub const MAX_STYLE_GAIN: f64 = 2.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HdrRadianceIssue {
    Negative,
    NonFinite,
    Unrepresentable,
    SourceUnavailable,
}

impl HdrRadianceIssue {
    fn message(self) -> &'static str {
        match self {
            Self::Negative => "raw radiance is negative",
            Self::NonFinite => "raw radiance is not finite",
            Self::Unrepresentable => "raw radiance is not representable as finite nonzero f32",
            Self::SourceUnavailable => "raw source/style composition is unavailable",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HdrRadianceRecord {
    Available,
    Unavailable(HdrRadianceIssue),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HdrRadianceTableIssue {
    RecordCount,
    Allocation,
    RetainedBudget,
    SizeOverflow,
}

impl HdrRadianceTableIssue {
    pub fn message(self) -> &'static str {
        match self {
            Self::RecordCount => "raw table exceeds the native detail record limit",
            Self::Allocation => "raw table allocation failed",
            Self::RetainedBudget => "raw table replacement exceeds the retained CPU budget",
            Self::SizeOverflow => "raw table retained size exceeds its checked bound",
        }
    }
}

#[derive(Debug)]
struct HdrRadianceReservation {
    bytes: usize,
}

impl HdrRadianceReservation {
    fn acquire(bytes: usize) -> Result<Self, HdrRadianceTableIssue> {
        #[allow(deprecated, reason = "Atomic::try_update requires Rust 1.95")]
        HDR_RETAINED_CPU_BYTES
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |retained| {
                retained
                    .checked_add(bytes)
                    .filter(|total| *total <= MAX_HDR_RETAINED_CPU_BYTES)
            })
            .map_err(|_| HdrRadianceTableIssue::RetainedBudget)?;
        Ok(Self { bytes })
    }
}

impl Drop for HdrRadianceReservation {
    fn drop(&mut self) {
        HDR_RETAINED_CPU_BYTES.fetch_sub(self.bytes, Ordering::AcqRel);
    }
}

#[derive(Debug)]
pub struct HdrRadiance {
    entries: Vec<[f32; 4]>,
    records: Vec<HdrRadianceRecord>,
    record_count: usize,
    issue: Option<HdrRadianceTableIssue>,
    _reservation: Option<HdrRadianceReservation>,
}

impl HdrRadiance {
    fn prepare(records: &DetailProps, baked: &BakedLighting, settings: &LightingSettings) -> Self {
        match Self::prepare_checked(records, baked, settings) {
            Ok(table) => table,
            Err(issue) => Self {
                entries: Vec::new(),
                records: Vec::new(),
                record_count: records.props.len(),
                issue: Some(issue),
                _reservation: None,
            },
        }
    }

    fn prepare_checked(
        records: &DetailProps,
        baked: &BakedLighting,
        settings: &LightingSettings,
    ) -> Result<Self, HdrRadianceTableIssue> {
        if records.props.len() > source_formats::bsp::MAX_DETAIL_PROPS {
            return Err(HdrRadianceTableIssue::RecordCount);
        }
        let retained = records
            .props
            .len()
            .checked_mul(size_of::<[f32; 4]>() + size_of::<HdrRadianceRecord>())
            .and_then(|bytes| bytes.checked_add(size_of::<Self>() + 2 * size_of::<usize>()))
            .filter(|bytes| *bytes <= MAX_HDR_TABLE_CPU_BYTES)
            .ok_or(HdrRadianceTableIssue::SizeOverflow)?;
        let reservation = HdrRadianceReservation::acquire(retained)?;
        let mut entries = Vec::new();
        let mut outcomes = Vec::new();
        entries
            .try_reserve_exact(records.props.len())
            .map_err(|_| HdrRadianceTableIssue::Allocation)?;
        outcomes
            .try_reserve_exact(records.props.len())
            .map_err(|_| HdrRadianceTableIssue::Allocation)?;
        for prop in &records.props {
            let outcome = baked
                .modulation(prop, settings)
                .map_err(|_| HdrRadianceIssue::SourceUnavailable)
                .and_then(Self::pack);
            match outcome {
                Ok(entry) => {
                    entries.push(entry);
                    outcomes.push(HdrRadianceRecord::Available);
                }
                Err(issue) => {
                    entries.push([0.0; 4]);
                    outcomes.push(HdrRadianceRecord::Unavailable(issue));
                }
            }
        }
        let table = Self {
            entries,
            records: outcomes,
            record_count: records.props.len(),
            issue: None,
            _reservation: Some(reservation),
        };
        let actual_retained = table
            .retained_bytes()
            .map_err(|_| HdrRadianceTableIssue::SizeOverflow)?;
        if actual_retained > retained {
            return Err(HdrRadianceTableIssue::SizeOverflow);
        }
        Ok(table)
    }

    fn pack(raw: [f64; 3]) -> Result<[f32; 4], HdrRadianceIssue> {
        let mut entry = [0.0; 4];
        for (packed, value) in entry[..3].iter_mut().zip(raw) {
            if !value.is_finite() {
                return Err(HdrRadianceIssue::NonFinite);
            }
            if value < 0.0 {
                return Err(HdrRadianceIssue::Negative);
            }
            let converted = value as f32;
            if value > f64::from(f32::MAX)
                || !converted.is_finite()
                || (value > 0.0 && converted == 0.0)
            {
                return Err(HdrRadianceIssue::Unrepresentable);
            }
            *packed = converted;
        }
        Ok(entry)
    }

    pub fn entries(&self) -> &[[f32; 4]] {
        &self.entries
    }

    pub fn records(&self) -> &[HdrRadianceRecord] {
        &self.records
    }

    pub fn record_count(&self) -> usize {
        self.record_count
    }

    pub fn issue(&self) -> Option<HdrRadianceTableIssue> {
        self.issue
    }

    pub fn gpu_bytes(&self) -> Result<usize, String> {
        self.entries
            .len()
            .checked_mul(size_of::<[f32; 4]>())
            .filter(|bytes| *bytes <= MAX_HDR_TABLE_BYTES)
            .ok_or_else(|| "Compiled detail HDR table exceeds its GPU byte bound".into())
    }

    pub fn retained_bytes(&self) -> Result<usize, String> {
        self.entries
            .capacity()
            .checked_mul(size_of::<[f32; 4]>())
            .and_then(|bytes| {
                bytes.checked_add(
                    self.records
                        .capacity()
                        .checked_mul(size_of::<HdrRadianceRecord>())?,
                )
            })
            .and_then(|bytes| bytes.checked_add(size_of::<Self>() + 2 * size_of::<usize>()))
            .ok_or_else(|| "Compiled detail HDR retained size overflow".into())
    }

    pub fn validate_drawn(&self, ordinals: &[u32]) -> Result<(), String> {
        if ordinals.is_empty() {
            return Ok(());
        }
        if let Some(issue) = self.issue {
            return Err(format!(
                "Compiled detail HDR unavailable: {}",
                issue.message()
            ));
        }
        if self.record_count > source_formats::bsp::MAX_DETAIL_PROPS
            || self.entries.len() != self.record_count
            || self.records.len() != self.record_count
            || ordinals.len() > source_formats::bsp::MAX_DETAIL_PROPS
        {
            return Err("Compiled detail HDR table and draw ordinals are inconsistent".into());
        }
        for &ordinal in ordinals {
            let record = usize::try_from(ordinal)
                .ok()
                .and_then(|index| self.records.get(index))
                .ok_or("Compiled detail HDR draw ordinal exceeds the retained table")?;
            if let HdrRadianceRecord::Unavailable(issue) = record {
                return Err(format!(
                    "Detail record {ordinal} HDR unavailable: {}",
                    issue.message()
                ));
            }
        }
        Ok(())
    }

    pub fn max_drawn(&self, ordinals: &[u32]) -> Result<[f64; 3], String> {
        self.validate_drawn(ordinals)?;
        let mut maximum = [0.0f64; 3];
        for &ordinal in ordinals {
            let entry = self.entries[ordinal as usize];
            for (bound, value) in maximum.iter_mut().zip(entry) {
                *bound = bound.max(f64::from(value));
            }
        }
        Ok(maximum)
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Lighting {
    #[default]
    EditorShading,
    BakedLdr,
    BakedRadiance,
}

impl Lighting {
    pub fn name(self) -> &'static str {
        match self {
            Self::EditorShading => "editor_shading",
            Self::BakedLdr => "baked_ldr",
            Self::BakedRadiance => "baked_radiance",
        }
    }

    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "editor_shading" => Ok(Self::EditorShading),
            "baked_ldr" => Ok(Self::BakedLdr),
            "baked_radiance" => Ok(Self::BakedRadiance),
            _ => Err(
                "Compiled detail lighting must be editor_shading, baked_ldr or baked_radiance"
                    .into(),
            ),
        }
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub struct StyleGain {
    #[schemars(range(min = 1, max = 63))]
    pub style: u8,
    #[schemars(range(min = 0, max = MAX_STYLE_GAIN))]
    pub gain: f64,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct MapStartStyles {
    style_time_seconds: f64,
    #[serde(skip)]
    gains: Box<[f32; 64]>,
    #[serde(skip)]
    dynamic_lights: Option<Arc<SettledDetailLights>>,
}

impl MapStartStyles {
    pub fn new(
        patterns: &AuthoredLightStyles,
        seconds: f64,
        dynamic_lights: Option<Arc<SettledDetailLights>>,
    ) -> Result<Self, String> {
        if !seconds.is_finite() || seconds < 0.0 {
            return Err("Map-start detail style time must be finite and nonnegative".into());
        }
        let gains = patterns
            .gains_at(seconds as f32)
            .map_err(|error| error.to_string())?;
        Ok(Self {
            style_time_seconds: seconds,
            gains: Box::new(gains),
            dynamic_lights,
        })
    }

    pub fn time_seconds(&self) -> f64 {
        self.style_time_seconds
    }
}

#[derive(Debug, Default, Clone, PartialEq, serde::Serialize)]
pub struct LightingSettings {
    pub mode: Lighting,
    pub channel: crate::LightingChannel,
    pub exposure_ev: f64,
    pub modulation_profile: ModulationProfile,
    pub style_gains: Vec<StyleGain>,
    pub spot_falloff: Option<f32>,
    pub light_order: Option<Vec<u8>>,
    #[serde(flatten)]
    pub map_start_styles: Option<MapStartStyles>,
}

#[derive(
    Debug,
    Default,
    Clone,
    Copy,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ModulationProfile {
    #[default]
    EditorLinear,
    NativeDetail,
}

#[derive(Debug, Clone, Copy)]
pub struct NativeDetailColor {
    pub linear: [f32; 3],
    pub bytes: [u8; 3],
    pub modulation: [f32; 3],
    pub uses_stored_base_only: bool,
}

impl LightingSettings {
    pub fn settled_dynamic_lights(&self) -> bool {
        self.map_start_styles
            .as_ref()
            .is_some_and(|styles| styles.dynamic_lights.is_some())
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.spot_falloff.is_some() || self.light_order.is_some() {
            let lights = self
                .map_start_styles
                .as_ref()
                .and_then(|styles| styles.dynamic_lights.as_ref())
                .ok_or("Spot falloff and light order require Settled dynamic lights")?;
            if self.light_order.is_some()
                && self.modulation_profile != ModulationProfile::NativeDetail
            {
                return Err("Light order requires Native detail modulation".into());
            }
            lights
                .validate_preview(self.spot_falloff, self.light_order.as_deref())
                .map_err(|error| error.to_string())?;
        }
        if !self.exposure_ev.is_finite()
            || !(MIN_EXPOSURE_EV..=MAX_EXPOSURE_EV).contains(&self.exposure_ev)
        {
            return Err("Compiled detail exposure must be finite and between -8 and 8 EV".into());
        }
        if self.style_gains.len() > 63 {
            return Err("Compiled detail preview accepts at most 63 style gains".into());
        }
        if self.map_start_styles.is_some() && !self.style_gains.is_empty() {
            return Err("Map-start detail styles cannot use manual gains".into());
        }
        let mut seen = [false; 64];
        for entry in &self.style_gains {
            if !(1..=63).contains(&entry.style)
                || seen[usize::from(entry.style)]
                || !entry.gain.is_finite()
                || !(0.0..=MAX_STYLE_GAIN).contains(&entry.gain)
            {
                return Err(
                    "Compiled detail gains require distinct styles 1–63 and finite gains 0–2"
                        .into(),
                );
            }
            seen[usize::from(entry.style)] = true;
        }
        if self.mode != Lighting::BakedRadiance
            && (self.channel != crate::LightingChannel::Ldr
                || self.exposure_ev != 0.0
                || self.modulation_profile != ModulationProfile::EditorLinear
                || !self.style_gains.is_empty()
                || self.map_start_styles.is_some())
        {
            return Err(
                "Channel, exposure, modulation and style options require Baked radiance".into(),
            );
        }
        Ok(())
    }

    pub fn gain(&self, style: u8) -> f64 {
        if let Some(styles) = &self.map_start_styles {
            return styles
                .gains
                .get(usize::from(style))
                .copied()
                .map_or(0.0, f64::from);
        }
        if style == 0 {
            return 1.0;
        }
        self.style_gains
            .iter()
            .find(|entry| entry.style == style)
            .map_or(0.0, |entry| entry.gain)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StaticSource {
    SharedNativeBase,
    SelectedChannelStyleZero,
    SharedNativeBaseAndSelectedChannelStyleZero,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StaticLighting {
    pub source: StaticSource,
    pub style_zero: Option<RgbExp32>,
    pub linear: [f64; 3],
}

#[derive(Debug, Default, Clone)]
pub struct BakedLighting {
    pub ldr: Option<Vec<DetailPropLighting>>,
    pub hdr: Option<Vec<DetailPropLighting>>,
    pub base_channel: Option<crate::LightingChannel>,
}

impl BakedLighting {
    pub fn table(&self, channel: crate::LightingChannel) -> Option<&[DetailPropLighting]> {
        match channel {
            crate::LightingChannel::Ldr => self.ldr.as_deref(),
            crate::LightingChannel::Hdr => self.hdr.as_deref(),
        }
    }

    pub fn validate(&self, records: &DetailProps) -> Result<(), String> {
        records
            .validate_lighting(self.ldr.as_deref(), self.hdr.as_deref())
            .map_err(|error| error.to_string())
    }

    pub fn channel_issue(
        &self,
        records: &DetailProps,
        channel: crate::LightingChannel,
    ) -> Option<String> {
        if self.base_channel.is_none() {
            return Some(
                "Baked radiance requires a lit build; Fullbright has no baked channel".into(),
            );
        }
        if channel == crate::LightingChannel::Hdr
            && self.base_channel != Some(crate::LightingChannel::Hdr)
        {
            return Some("The retained build did not produce an HDR lighting channel".into());
        }
        if records.props.iter().any(|prop| prop.light_style_count != 0)
            && self.table(channel).is_none()
        {
            return Some(format!(
                "The selected {} detail style table is absent",
                channel.name()
            ));
        }
        None
    }

    pub fn available_styles(&self, records: &DetailProps) -> Vec<u8> {
        let mut styles = std::collections::BTreeSet::new();
        for channel in [crate::LightingChannel::Ldr, crate::LightingChannel::Hdr] {
            for prop in &records.props {
                if let Ok(range) = self.extras(prop, channel) {
                    styles.extend(
                        range
                            .iter()
                            .map(|entry| entry.style)
                            .filter(|&style| style != 0),
                    );
                }
            }
        }
        styles.into_iter().collect()
    }

    pub fn has_channel_static(&self, records: &DetailProps) -> bool {
        [crate::LightingChannel::Ldr, crate::LightingChannel::Hdr]
            .into_iter()
            .any(|channel| {
                records.props.iter().any(|prop| {
                    self.extras(prop, channel)
                        .is_ok_and(|entries| entries.iter().any(|entry| entry.style == 0))
                })
            })
    }

    pub fn extras(
        &self,
        prop: &DetailProp,
        channel: crate::LightingChannel,
    ) -> Result<&[DetailPropLighting], String> {
        if prop.light_style_count == 0 {
            return Ok(&[]);
        }
        let table = self
            .table(channel)
            .ok_or("Selected detail style table is absent")?;
        let start = prop.light_styles as usize;
        start
            .checked_add(usize::from(prop.light_style_count))
            .and_then(|end| table.get(start..end))
            .ok_or_else(|| "Detail style range exceeds the selected table".into())
    }

    pub fn linear(
        &self,
        prop: &DetailProp,
        settings: &LightingSettings,
    ) -> Result<[f64; 3], String> {
        let mut color = self.static_lighting(prop, settings.channel)?.linear;
        if let Some(styles) = &settings.map_start_styles {
            color = color.map(|value| value * settings.gain(0));
            if let Some(lights) = &styles.dynamic_lights
                && !prop.uses_fast_sprite_path()
            {
                let dynamic = lights
                    .sample(prop.origin, settings.spot_falloff)
                    .map_err(|error| error.to_string())?;
                for (total, value) in color.iter_mut().zip(dynamic) {
                    *total += f64::from(value);
                }
            }
        }
        for entry in self.extras(prop, settings.channel)? {
            if entry.style == 0 {
                continue;
            }
            let gain = settings.gain(entry.style);
            for (total, value) in color.iter_mut().zip(baked_ldr_linear(entry.lighting)) {
                *total += value * gain;
            }
        }
        Ok(color)
    }

    pub fn native_detail_color(
        &self,
        prop: &DetailProp,
        settings: &LightingSettings,
    ) -> Result<NativeDetailColor, String> {
        let styles = settings
            .map_start_styles
            .as_ref()
            .ok_or("Native detail modulation requires Map-start styles")?;
        if prop.kind > 3 {
            return Err("Native detail modulation requires supported model or card records".into());
        }
        let base_scale = native_texlight_scale(prop.lighting.exponent);
        let base = prop.lighting.rgb.map(|byte| f32::from(byte) * base_scale);
        let mut linear = [base; 3];
        let uses_stored_base_only = prop.uses_fast_sprite_path();
        if !uses_stored_base_only {
            let (compiled, [minimum, maximum]) =
                styles
                    .dynamic_lights
                    .as_ref()
                    .map_or(Ok(([0.0; 3], [[0.0; 3]; 2])), |lights| {
                        lights
                            .sample_order_bounds(
                                prop.origin,
                                settings.spot_falloff,
                                settings.light_order.as_deref(),
                            )
                            .map_err(|error| error.to_string())
                    })?;
            let candidate_count = if minimum == maximum { 1 } else { linear.len() };
            let candidates = &mut linear[..candidate_count];
            let base = base.map(|value| value * styles.gains[0]);
            for (sum, dynamic) in candidates.iter_mut().zip([compiled, minimum, maximum]) {
                *sum = std::array::from_fn(|axis| base[axis] + dynamic[axis]);
            }
            for entry in self.extras(prop, settings.channel)? {
                let gain = *styles
                    .gains
                    .get(usize::from(entry.style))
                    .ok_or("Native detail style exceeds the 64-style range")?;
                if gain == 0.0 {
                    continue;
                }
                let scale = native_texlight_scale(entry.lighting.exponent);
                let weighted = entry
                    .lighting
                    .rgb
                    .map(|byte| (f32::from(byte) * gain) * scale);
                for sum in candidates.iter_mut() {
                    for (total, contribution) in sum.iter_mut().zip(weighted) {
                        *total += contribution;
                    }
                }
            }
        }
        let [linear, minimum, maximum] = linear;
        let transfer = NATIVE_DETAIL_TRANSFER.get_or_init(NativeDetailTransfer::new);
        let bytes = transfer.lookup(linear)?;
        // The ordered style additions and gamma lookup are monotone in each channel.
        if minimum != maximum && transfer.lookup(minimum)? != transfer.lookup(maximum)? {
            return Err(
                "Settled lights give different native colours in different orders. Set Light order for this preview".into(),
            );
        }
        let decode = if prop.kind == 0 {
            &transfer.decode_model
        } else {
            &transfer.decode_card
        };
        let modulation = bytes.map(|byte| decode[usize::from(byte)]);
        Ok(NativeDetailColor {
            linear,
            bytes,
            modulation,
            uses_stored_base_only,
        })
    }

    fn modulation(
        &self,
        prop: &DetailProp,
        settings: &LightingSettings,
    ) -> Result<[f64; 3], String> {
        match settings.modulation_profile {
            ModulationProfile::EditorLinear => self.linear(prop, settings),
            ModulationProfile::NativeDetail => self
                .native_detail_color(prop, settings)
                .map(|color| color.modulation.map(f64::from)),
        }
    }

    pub fn static_lighting(
        &self,
        prop: &DetailProp,
        channel: crate::LightingChannel,
    ) -> Result<StaticLighting, String> {
        let style_zero = self
            .extras(prop, channel)?
            .iter()
            .find(|entry| entry.style == 0)
            .map(|entry| entry.lighting);
        let mut linear = baked_ldr_linear(prop.lighting);
        if let Some(color) = style_zero {
            for (total, value) in linear.iter_mut().zip(baked_ldr_linear(color)) {
                *total += value;
            }
        }
        let source = match (style_zero.is_some(), prop.lighting.rgb != [0; 3]) {
            (false, _) => StaticSource::SharedNativeBase,
            (true, false) => StaticSource::SelectedChannelStyleZero,
            (true, true) => StaticSource::SharedNativeBaseAndSelectedChannelStyleZero,
        };
        Ok(StaticLighting {
            source,
            style_zero,
            linear,
        })
    }

    pub fn baked_ldr_issue(&self, records: &DetailProps) -> Option<String> {
        for (ordinal, prop) in records.props.iter().enumerate() {
            let entries = match self.extras(prop, crate::LightingChannel::Ldr) {
                Ok(entries) => entries,
                Err(error) => return Some(format!("Detail record {ordinal}: {error}")),
            };
            let runtime_styles = entries.iter().filter(|entry| entry.style != 0).count();
            if runtime_styles != 0 {
                return Some(format!(
                    "Detail record {ordinal} uses {runtime_styles} runtime light styles; Baked LDR requires static lighting only"
                ));
            }
        }
        None
    }

    pub fn colors(
        &self,
        records: &DetailProps,
        settings: &LightingSettings,
    ) -> Result<Vec<[f64; 3]>, String> {
        settings.validate()?;
        self.validate(records)?;
        if settings.mode == Lighting::EditorShading {
            return Ok(Vec::new());
        }
        if settings.mode == Lighting::BakedLdr {
            if let Some(issue) = self.baked_ldr_issue(records) {
                return Err(issue);
            }
            return records
                .props
                .iter()
                .map(|prop| {
                    self.static_lighting(prop, crate::LightingChannel::Ldr)
                        .map(|color| color.linear)
                })
                .collect();
        }
        if let Some(issue) = self.channel_issue(records, settings.channel) {
            return Err(issue);
        }
        if settings.modulation_profile == ModulationProfile::NativeDetail
            && records.props.is_empty()
        {
            return Err("Native detail modulation requires compiled detail records".into());
        }
        let available = self.available_styles(records);
        if settings
            .style_gains
            .iter()
            .any(|entry| !available.contains(&entry.style))
        {
            return Err(
                "Compiled detail gain names a style absent from the retained receivers".into(),
            );
        }
        let exposure = 2.0f64.powf(settings.exposure_ev);
        let mut colors = Vec::with_capacity(records.props.len());
        for (ordinal, prop) in records.props.iter().enumerate() {
            let exposed = self
                .modulation(prop, settings)
                .map_err(|error| format!("Detail record {ordinal}: {error}"))?
                .map(|value| value * exposure);
            if exposed
                .iter()
                .any(|value| !value.is_finite() || *value > f64::from(f32::MAX))
            {
                return Err(format!(
                    "Detail record {ordinal} exposed radiance exceeds finite GPU range"
                ));
            }
            colors.push(exposed);
        }
        Ok(colors)
    }
}

pub fn baked_ldr_linear(color: RgbExp32) -> [f64; 3] {
    color.linear().map(|channel| channel / 255.0)
}

fn native_texlight_scale(exponent: i8) -> f32 {
    (2.0f64.powi(i32::from(exponent)) / 255.0) as f32
}

const NATIVE_GAMMA_ENTRIES: usize = 1024;
const NATIVE_DETAIL_GAMMA: f32 = 2.2;
static NATIVE_DETAIL_TRANSFER: OnceLock<NativeDetailTransfer> = OnceLock::new();

struct NativeDetailTransfer {
    encode: [u8; NATIVE_GAMMA_ENTRIES],
    decode_card: [f32; 256],
    decode_model: [f32; 256],
}

impl NativeDetailTransfer {
    fn new() -> Self {
        let step = 1.0 / (NATIVE_GAMMA_ENTRIES - 1) as f64;
        let encoding_gamma = 1.0 / f64::from(NATIVE_DETAIL_GAMMA);
        Self {
            encode: std::array::from_fn(|index| {
                (255.0 * (index as f64 * step).powf(encoding_gamma)) as u8
            }),
            decode_card: std::array::from_fn(|byte| {
                (byte as f32 / 255.0).powf(NATIVE_DETAIL_GAMMA)
            }),
            decode_model: std::array::from_fn(|byte| {
                let gamma = byte as f32 * (1.0 / 255.0);
                // UnlitGeneric's scalar material GammaToLinear saturates before indexing its table.
                if gamma >= 0.95 {
                    1.0
                } else {
                    gamma.powf(NATIVE_DETAIL_GAMMA)
                }
            }),
        }
    }

    fn lookup(&self, linear: [f32; 3]) -> Result<[u8; 3], String> {
        let scaled = linear.map(|value| value * (NATIVE_GAMMA_ENTRIES - 1) as f32);
        if scaled
            .iter()
            .any(|value| !(0.0..2_147_483_648.0).contains(value))
        {
            return Err(
                "Compiled detail lighting exceeds the native gamma lookup input range".into(),
            );
        }
        Ok(scaled.map(|value| self.encode[(value as usize).min(NATIVE_GAMMA_ENTRIES - 1)]))
    }
}

#[derive(Debug, Clone)]
pub struct Part {
    pub ordinal: usize,
    pub vertices: std::ops::Range<usize>,
    pub wires: std::ops::Range<usize>,
    pub billboards: std::ops::Range<usize>,
    pub bounds: [DVec3; 2],
}

impl Part {
    pub fn intersects(&self, region: [DVec3; 2]) -> bool {
        self.bounds[0].cmple(region[1]).all() && self.bounds[1].cmpge(region[0]).all()
    }
}

const NATIVE_DETAIL_DISTANCE: f32 = 1200.0;
const NATIVE_DETAIL_FADE_WIDTH: f32 = 400.0;

#[derive(Debug, Clone, Copy)]
pub struct DistanceFade {
    cutoff_squared: f32,
    start_squared: f32,
}

impl Default for DistanceFade {
    fn default() -> Self {
        let start = NATIVE_DETAIL_DISTANCE - NATIVE_DETAIL_FADE_WIDTH;
        Self {
            cutoff_squared: NATIVE_DETAIL_DISTANCE * NATIVE_DETAIL_DISTANCE,
            start_squared: start * start,
        }
    }
}

impl DistanceFade {
    pub fn from_controller(fade_width: f32, cutoff: f32) -> Result<Self, String> {
        if !fade_width.is_finite() || fade_width <= 0.0 || !cutoff.is_finite() || cutoff <= 0.0 {
            return Err(
                "Detail controller fade width and cutoff must be positive and finite".into(),
            );
        }
        let cutoff = cutoff.min(NATIVE_DETAIL_DISTANCE);
        let start = (cutoff - fade_width.min(NATIVE_DETAIL_FADE_WIDTH)).max(0.0);
        let cutoff_squared = cutoff * cutoff;
        let start_squared = start * start;
        if start_squared > cutoff_squared - 1.0 {
            return Err(
                "Detail controller needs a cutoff of at least 1 unit and a squared fade interval of at least 1 square unit"
                    .into(),
            );
        }
        Ok(Self {
            cutoff_squared,
            start_squared,
        })
    }

    pub fn distances(self) -> [f32; 2] {
        [self.start_squared.sqrt(), self.cutoff_squared.sqrt()]
    }

    pub(crate) fn opacity(self, placement: FadePlacement, eye: Vec3, forward: Vec3) -> u8 {
        let delta = placement.origin - eye;
        let [x, y, z] = delta.to_array();
        let distance_squared = (x * x + y * y) + z * z;
        if !distance_squared.is_finite() || distance_squared >= self.cutoff_squared {
            return 0;
        }
        if placement.fast_sprite {
            let depth = (x * forward.x + y * forward.y) + z * forward.z;
            if depth.is_sign_negative() {
                return 0;
            }
        }
        if distance_squared <= self.start_squared
            || (self.start_squared == 0.0 && placement.scalar_sprite)
        {
            return u8::MAX;
        }
        let span = self.cutoff_squared - self.start_squared;
        if placement.fast_sprite {
            let fade = ((distance_squared - self.start_squared) * span.recip()).clamp(0.0, 1.0);
            ((1.0 - fade) * f32::from(u8::MAX)).round_ties_even() as u8
        } else {
            ((self.cutoff_squared - distance_squared) * (f32::from(u8::MAX) / span)) as u8
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct FadePlacement {
    pub(crate) origin: Vec3,
    fast_sprite: bool,
    scalar_sprite: bool,
}

impl FadePlacement {
    fn new(prop: &DetailProp, billboards: &[Billboard]) -> Result<Self, String> {
        let fast_sprite = prop.uses_fast_sprite_path();
        let origin = if fast_sprite {
            let [billboard] = billboards else {
                return Err("Fast detail sprite needs one billboard for distance fading".into());
            };
            billboard.origin
        } else {
            prop.origin
        };
        Ok(Self {
            origin: Vec3::from_array(origin),
            fast_sprite,
            scalar_sprite: prop.kind != 0 && !fast_sprite,
        })
    }
}

#[derive(Debug)]
pub(crate) struct FadeDraws {
    pub(crate) fade: DistanceFade,
    pub(crate) first_batch: usize,
    pub(crate) placements: Vec<FadePlacement>,
}

struct FadedBatches {
    indices: Vec<u32>,
    batches: Vec<Batch>,
    placements: Vec<FadePlacement>,
}

#[derive(Debug, Clone, Copy)]
pub struct Billboard {
    pub origin: [f32; 3],
    pub offsets: [[f32; 2]; 4],
    tag: f32,
}

impl Billboard {
    pub fn quad(self, eye: Vec3) -> [Vec3; 4] {
        let origin = Vec3::from_array(self.origin);
        if self.tag == FAST_BILLBOARD_TAG && eye.truncate() == origin.truncate() {
            return [origin; 4];
        }
        let [right, up] = model_facing::right_up(eye - origin, self.tag != FULL_BILLBOARD_TAG);
        self.offsets.map(|[x, y]| origin + right * x + up * y)
    }

    pub fn bounds(self) -> [DVec3; 2] {
        let radius = self
            .offsets
            .into_iter()
            .map(|[x, y]| f64::from(x).hypot(f64::from(y)))
            .fold(0.0f64, f64::max)
            + 1.0 / 64.0;
        let origin = DVec3::from_array(self.origin.map(f64::from));
        [origin - DVec3::splat(radius), origin + DVec3::splat(radius)]
    }

    fn new(prop: &DetailProp, sprite: DetailSprite) -> Result<Self, String> {
        if prop.kind != 1
            || !matches!(prop.orientation, 1 | 2)
            || !prop.scale.is_finite()
            || prop.scale <= 0.0
            || !Vec3::from_array(prop.origin).is_finite()
            || [
                sprite.upper_left,
                sprite.lower_right,
                sprite.texture_upper_left,
                sprite.texture_lower_right,
            ]
            .into_iter()
            .flatten()
            .any(|value| !value.is_finite())
            || sprite.upper_left[0] >= sprite.lower_right[0]
            || sprite.upper_left[1] <= sprite.lower_right[1]
        {
            return Err("Invalid compiled billboard geometry".into());
        }
        let [left, top] = sprite.upper_left.map(|value| value * prop.scale);
        let [right, bottom] = sprite.lower_right.map(|value| value * prop.scale);
        let mut origin = prop.origin;
        let (tag, offsets) = if prop.uses_fast_sprite_path() {
            // CS:S finds the bottom centre at yaw 270 before turning the card to the viewer.
            let (sin, cos) = 270.0_f32.to_radians().sin_cos();
            let shift = (right - left) * 0.5 + left;
            origin[0] += sin * shift;
            origin[1] -= cos * shift;
            origin[2] += bottom;
            let half = (sprite.lower_right[0] - sprite.upper_left[0]) * prop.scale * 0.5;
            let height = (sprite.upper_left[1] - sprite.lower_right[1]) * prop.scale;
            (
                FAST_BILLBOARD_TAG,
                [[-half, height], [-half, 0.0], [half, 0.0], [half, height]],
            )
        } else {
            let tag = if prop.orientation == 1 {
                FULL_BILLBOARD_TAG
            } else {
                VERTICAL_BILLBOARD_TAG
            };
            (
                tag,
                [[left, top], [left, bottom], [right, bottom], [right, top]],
            )
        };
        if !Vec3::from_array(origin).is_finite()
            || offsets
                .into_iter()
                .flatten()
                .any(|value| !value.is_finite())
        {
            return Err("Compiled billboard origin and offsets must be finite".into());
        }
        Ok(Self {
            origin,
            offsets,
            tag,
        })
    }
}

fn authored_card_rotation(angles: [f32; 3]) -> DQuat {
    let radians = DVec3::from_array(angles.map(f64::from)).map(f64::to_radians);
    DQuat::from_euler(EulerRot::ZYX, radians.y, radians.x, radians.z)
}

pub fn rest_quads(prop: &DetailProp, sprite: DetailSprite) -> Result<Vec<[DVec3; 4]>, String> {
    if [
        sprite.upper_left,
        sprite.lower_right,
        sprite.texture_upper_left,
        sprite.texture_lower_right,
    ]
    .into_iter()
    .flatten()
    .any(|value| !value.is_finite())
        || !(1..=3).contains(&prop.kind)
        || prop.orientation > 2
        || !prop.scale.is_finite()
        || prop.scale <= 0.0
        || sprite.upper_left[0] >= sprite.lower_right[0]
        || sprite.upper_left[1] <= sprite.lower_right[1]
        || prop.orientation != 0
        || prop.kind == 2 && (prop.shape_angle != 0 || prop.shape_size != 0)
    {
        return Err("Unsupported compiled detail card geometry".into());
    }
    let origin = DVec3::from_array(prop.origin.map(f64::from));
    let rotation = authored_card_rotation(prop.angles);
    let width = f64::from(sprite.lower_right[0]) - f64::from(sprite.upper_left[0]);
    let height = f64::from(sprite.lower_right[1]) - f64::from(sprite.upper_left[1]);
    let mut quads = Vec::with_capacity(4);
    if prop.kind == 2 {
        let base = rotation * DVec3::Z * f64::from(sprite.upper_left[1]);
        let vertical = rotation * DVec3::Z * height;
        for axis in [DVec3::NEG_X, DVec3::Y, DVec3::X, DVec3::NEG_Y] {
            let horizontal = rotation * axis * (width * 0.5);
            quads.push([
                base,
                base + vertical,
                base + vertical + horizontal,
                base + horizontal,
            ]);
        }
    } else {
        let branches = if prop.kind == 3 { 3 } else { 1 };
        for branch in 0..branches {
            let basis = rotation
                * DQuat::from_euler(
                    EulerRot::ZYX,
                    f64::from(branch) * std::f64::consts::TAU / 3.0,
                    if prop.kind == 3 {
                        f64::from(prop.shape_angle).to_radians()
                    } else {
                        0.0
                    },
                    0.0,
                );
            let right = basis * DVec3::NEG_Y;
            let up = basis * DVec3::Z;
            let offset = if prop.kind == 3 {
                basis * DVec3::X * f64::from(f32::from(prop.shape_size) * (1.0_f32 / 255.0)) * width
            } else {
                DVec3::ZERO
            };
            let base = right * f64::from(sprite.upper_left[0])
                + up * f64::from(sprite.upper_left[1])
                + offset;
            let horizontal = right * width;
            let vertical = up * height;
            quads.push([
                base,
                base + vertical,
                base + vertical + horizontal,
                base + horizontal,
            ]);
        }
    }
    for quad in &mut quads {
        for point in quad {
            *point = origin + *point * f64::from(prop.scale);
            if !point.is_finite()
                || point.abs().max_element() > map_core::checks::SOURCE_COORDINATE_LIMIT
            {
                return Err("Compiled detail card bounds exceed finite Source coordinates".into());
            }
        }
    }
    Ok(quads)
}

pub fn model_scene(fs: &GameFs, materials: &mut MaterialLibrary, models: &[Instance]) -> SceneMesh {
    let document = map_core::Document::empty();
    SceneMesh::build_with_reference_models_filtered(
        document.vmf(),
        fs,
        materials,
        (&HashSet::new(), &HashSet::new()),
        &[],
        (&[], &BTreeMap::new()),
        (&BTreeMap::new(), &[]),
        None,
        true,
        false,
        false,
        false,
        models,
        |_| false,
    )
}

impl SceneMesh {
    pub fn set_compiled_detail_lighting(
        &mut self,
        records: &DetailProps,
        lighting: Lighting,
    ) -> Result<(), String> {
        self.set_compiled_detail_lighting_options(
            records,
            &BakedLighting::default(),
            &LightingSettings {
                mode: lighting,
                ..Default::default()
            },
        )
    }

    pub fn set_compiled_detail_lighting_options(
        &mut self,
        records: &DetailProps,
        baked: &BakedLighting,
        settings: &LightingSettings,
    ) -> Result<(), String> {
        let radiance = baked.colors(records, settings)?;
        if records.props.len() > source_formats::bsp::MAX_DETAIL_PROPS
            || self.detail_parts.len() != records.props.len()
        {
            return Err("Compiled detail lighting requires complete native record ranges".into());
        }
        let mut seen = vec![false; records.props.len()];
        let mut cursor = 0;
        for part in &self.detail_parts {
            if part.ordinal >= seen.len()
                || seen[part.ordinal]
                || part.vertices.start != cursor
                || part.vertices.start > part.vertices.end
                || part.vertices.end > self.vertices.len()
            {
                return Err("Compiled detail lighting ranges are inconsistent".into());
            }
            seen[part.ordinal] = true;
            cursor = part.vertices.end;
        }
        if cursor != self.vertices.len() {
            return Err("Compiled detail lighting ranges are incomplete".into());
        }
        let mut hdr_ordinals = Vec::new();
        let mut hdr_draw_issue = None;
        let hdr = if settings.mode == Lighting::BakedRadiance {
            if hdr_ordinals.try_reserve_exact(records.props.len()).is_err() {
                hdr_draw_issue = Some(HdrRadianceTableIssue::Allocation);
            } else if hdr_ordinals.capacity() > source_formats::bsp::MAX_DETAIL_PROPS {
                hdr_ordinals = Vec::new();
                hdr_draw_issue = Some(HdrRadianceTableIssue::SizeOverflow);
            }
            for part in &self.detail_parts {
                let ordinal = u32::try_from(part.ordinal)
                    .map_err(|_| "Compiled detail ordinal exceeds renderer bounds")?;
                ordinal
                    .checked_mul(1 << LIGHTING_RECEIVER_KIND_BITS)
                    .ok_or("Compiled detail receiver ordinal overflow")?;
                if hdr_draw_issue.is_none() && !part.vertices.is_empty() {
                    hdr_ordinals.push(ordinal);
                }
            }
            Some(Arc::new(HdrRadiance::prepare(records, baked, settings)))
        } else {
            None
        };
        for part in &self.detail_parts {
            let color = match settings.mode {
                Lighting::EditorShading | Lighting::BakedRadiance => [255; 3],
                Lighting::BakedLdr => radiance[part.ordinal]
                    .map(|channel| (channel.clamp(0.0, 1.0) * 255.0).round() as u8),
            };
            for vertex in &mut self.vertices[part.vertices.clone()] {
                vertex.color[..3].copy_from_slice(&color);
                vertex.baked_irradiance = if settings.mode == Lighting::BakedRadiance {
                    radiance[part.ordinal].map(|value| value as f32)
                } else {
                    [0.0; 3]
                };
                vertex.lighting_receiver = match settings.mode {
                    Lighting::EditorShading => 0,
                    Lighting::BakedLdr => BAKED_LIGHTING_RECEIVER,
                    Lighting::BakedRadiance => {
                        ((part.ordinal as u32) << LIGHTING_RECEIVER_KIND_BITS)
                            | BAKED_RADIANCE_RECEIVER
                    }
                };
            }
        }
        self.compiled_detail_hdr = hdr;
        self.compiled_detail_hdr_ordinals = hdr_ordinals;
        self.compiled_detail_hdr_draw_issue = hdr_draw_issue;
        Ok(())
    }

    pub fn add_compiled_detail_card(
        &mut self,
        material: usize,
        ordinal: usize,
        prop: &DetailProp,
        sprite: DetailSprite,
    ) -> Result<(), String> {
        let mut prop = *prop;
        prop.scale = prop
            .native_sprite_scale()
            .map_err(|error| error.to_string())?;
        let [mut left, top] = sprite.texture_upper_left;
        let [mut right, bottom] = sprite.texture_lower_right;
        // The client toggles on every BSP record, including models and shaped sprites.
        if prop.kind == 1 && ordinal.is_multiple_of(2) {
            std::mem::swap(&mut left, &mut right);
        }
        let uvs = [[left, top], [left, bottom], [right, bottom], [right, top]];
        if prop.kind == 1 && matches!(prop.orientation, 1 | 2) {
            return self.add_compiled_detail_billboard(
                material,
                Billboard::new(&prop, sprite)?,
                uvs,
            );
        }
        let quads = rest_quads(&prop, sprite)?;
        let vertices = quads.len() * 4;
        let indices = quads.len() * 12;
        self.check_compiled_detail_capacity(vertices, indices)?;
        let first_index = self.indices.len() as u32;
        for (branch, quad) in quads.into_iter().enumerate() {
            let first = self.vertices.len() as u32;
            let normal = (quad[1] - quad[0])
                .cross(quad[2] - quad[0])
                .normalize_or_zero()
                .as_vec3()
                .to_array();
            for (index, point) in quad.into_iter().enumerate() {
                let mut uv = uvs[index];
                if prop.kind == 2 {
                    let middle = (left + right) * 0.5;
                    uv[0] = if index < 2 {
                        middle
                    } else if branch == 0 || branch == 3 {
                        right
                    } else {
                        left
                    };
                }
                self.vertices.push(Vertex {
                    position: point.as_vec3().to_array(),
                    normal,
                    uv,
                    color: [255, 255, 255, 0],
                    lightmap: [0.0, 0.0, -1.0],
                    smoothing: 0,
                    opacity: 1.0,
                    texture_flags: 0,
                    tangent: [0.0; 4],
                    baked_irradiance: [0.0; 3],
                    lighting_receiver: 0,
                });
                self.mins = self.mins.min(point.as_vec3());
                self.maxs = self.maxs.max(point.as_vec3());
            }
            self.indices
                .extend([0, 1, 2, 0, 2, 3, 2, 1, 0, 3, 2, 0].map(|index| first + index));
            for (a, b) in CARD_WIRE_EDGES {
                self.wire_lines.extend([a, b].map(|index| LineVertex {
                    position: quad[index].as_vec3().to_array(),
                    color: [90, 125, 150, 255],
                }));
            }
        }
        self.batches.push(Batch {
            material,
            first_index,
            index_count: self.indices.len() as u32 - first_index,
            rope: false,
            model_translucent: true,
        });
        Ok(())
    }

    fn add_compiled_detail_billboard(
        &mut self,
        material: usize,
        billboard: Billboard,
        uvs: [[f32; 2]; 4],
    ) -> Result<(), String> {
        self.check_compiled_detail_capacity(4, 12)?;
        let first = self.vertices.len() as u32;
        let first_index = self.indices.len() as u32;
        for (offset, uv) in billboard.offsets.into_iter().zip(uvs) {
            self.vertices.push(Vertex {
                position: billboard.origin,
                normal: [0.0, 0.0, 1.0],
                uv,
                color: [255, 255, 255, 0],
                lightmap: [offset[0], offset[1], billboard.tag],
                smoothing: 0,
                opacity: 1.0,
                texture_flags: 0,
                tangent: [0.0; 4],
                baked_irradiance: [0.0; 3],
                lighting_receiver: 0,
            });
        }
        self.indices
            .extend([0, 1, 2, 0, 2, 3, 2, 1, 0, 3, 2, 0].map(|index| first + index));
        self.batches.push(Batch {
            material,
            first_index,
            index_count: 12,
            rope: false,
            model_translucent: true,
        });
        let [mins, maxs] = billboard.bounds();
        self.mins = self.mins.min(mins.as_vec3());
        self.maxs = self.maxs.max(maxs.as_vec3());
        self.detail_billboards.push(billboard);
        Ok(())
    }

    pub fn check_compiled_detail_capacity(
        &self,
        vertices: usize,
        indices: usize,
    ) -> Result<(), String> {
        let vertices = self
            .vertices
            .len()
            .checked_add(vertices)
            .ok_or("Compiled detail vertex count overflow")?;
        let indices = self
            .indices
            .len()
            .checked_add(indices)
            .ok_or("Compiled detail index count overflow")?;
        let bytes = vertices
            .checked_mul(size_of::<Vertex>())
            .and_then(|bytes| {
                bytes.checked_add(
                    indices.checked_mul(size_of::<u32>() + 2 * size_of::<LineVertex>())?,
                )
            })
            .and_then(|bytes| bytes.checked_mul(2))
            .and_then(|bytes| bytes.checked_add(size_of::<Self>() - HDR_SCENE_METADATA_BYTES));
        if vertices > MAX_VERTICES
            || indices > MAX_INDICES
            || bytes.is_none_or(|bytes| bytes > MAX_BYTES)
        {
            return Err("Compiled details exceed the 32 MiB geometry budget".into());
        }
        Ok(())
    }

    pub fn compiled_detail_bytes(&self) -> usize {
        size_of::<Self>() - HDR_SCENE_METADATA_BYTES
            + self.vertices.capacity() * size_of::<Vertex>()
            + self.indices.capacity() * size_of::<u32>()
            + self.batches.capacity() * size_of::<Batch>()
            + self.wire_lines.capacity() * size_of::<LineVertex>()
            + self.detail_billboards.capacity() * size_of::<Billboard>()
            + self.detail_parts.capacity() * size_of::<Part>()
            + self.detail_model_wire_ranges.capacity() * size_of::<ModelWireRange>()
            + self.compiled_detail_fade.as_ref().map_or(0, |fade| {
                fade.placements.capacity() * size_of::<FadePlacement>()
            })
    }

    pub fn compiled_detail_hdr_retained_bytes(&self) -> Result<usize, String> {
        self.compiled_detail_hdr_ordinals
            .capacity()
            .checked_mul(size_of::<u32>())
            .filter(|bytes| *bytes <= MAX_HDR_DRAW_METADATA_BYTES)
            .and_then(|bytes| bytes.checked_add(HDR_SCENE_METADATA_BYTES))
            .and_then(|bytes| {
                bytes.checked_add(
                    self.compiled_detail_hdr
                        .as_ref()
                        .map_or(Ok(0), |table| table.retained_bytes())
                        .ok()?,
                )
            })
            .ok_or_else(|| "Compiled detail HDR retained metadata exceeds its checked bound".into())
    }

    pub fn validate_compiled_detail_hdr(&self) -> Result<(), String> {
        if let Some(issue) = self.compiled_detail_hdr_draw_issue {
            return Err(format!(
                "Compiled detail HDR unavailable: {}",
                issue.message()
            ));
        }
        if self.compiled_detail_hdr_ordinals.is_empty() {
            return Ok(());
        }
        self.compiled_detail_hdr
            .as_ref()
            .ok_or("Compiled detail HDR table is absent for required drawn records")?
            .validate_drawn(&self.compiled_detail_hdr_ordinals)
    }

    fn validate_compiled_detail_layout(&self) -> Result<(), String> {
        if self.detail_parts.len() > source_formats::bsp::MAX_DETAIL_PROPS {
            return Err("Compiled detail ranges exceed the native record limit".into());
        }
        let mut seen = Vec::new();
        seen.try_reserve_exact(self.detail_parts.len())
            .map_err(|_| "Compiled detail range metadata allocation failed")?;
        seen.resize(self.detail_parts.len(), false);
        let mut cursor = [0usize; 3];
        for part in &self.detail_parts {
            if part.ordinal >= seen.len() || seen[part.ordinal] {
                return Err("Compiled detail original record ordinals are inconsistent".into());
            }
            seen[part.ordinal] = true;
            for (slot, range, maximum) in [
                (0, &part.vertices, self.vertices.len()),
                (1, &part.wires, self.wire_lines.len()),
                (2, &part.billboards, self.detail_billboards.len()),
            ] {
                if range.start != cursor[slot] || range.start > range.end || range.end > maximum {
                    return Err("Compiled detail spatial ranges are inconsistent".into());
                }
                cursor[slot] = range.end;
            }
            for vertex in &self.vertices[part.vertices.clone()] {
                let kind = vertex.lighting_receiver & LIGHTING_RECEIVER_KIND_MASK;
                if self.compiled_detail_hdr.is_some() {
                    let ordinal = vertex.lighting_receiver >> LIGHTING_RECEIVER_KIND_BITS;
                    if kind != BAKED_RADIANCE_RECEIVER || ordinal as usize != part.ordinal {
                        return Err(
                            "Compiled detail vertex does not match its raw record ordinal".into(),
                        );
                    }
                } else if kind == BAKED_RADIANCE_RECEIVER {
                    return Err("Compiled detail radiance vertex has no paired raw table".into());
                }
            }
        }
        if cursor
            != [
                self.vertices.len(),
                self.wire_lines.len(),
                self.detail_billboards.len(),
            ]
        {
            return Err("Compiled detail spatial ranges are incomplete".into());
        }
        if let Some(table) = &self.compiled_detail_hdr {
            if table.record_count() != self.detail_parts.len()
                || (self.compiled_detail_hdr_draw_issue.is_none()
                    && !self.compiled_detail_hdr_ordinals.iter().copied().eq(self
                        .detail_parts
                        .iter()
                        .filter(|part| !part.vertices.is_empty())
                        .map(|part| part.ordinal as u32)))
            {
                return Err("Compiled detail raw table and native record ranges differ".into());
            }
        } else if !self.compiled_detail_hdr_ordinals.is_empty()
            || self.compiled_detail_hdr_draw_issue.is_some()
        {
            return Err("Compiled detail draw ordinals have no paired raw table".into());
        }
        self.compiled_detail_hdr_retained_bytes()?;
        for batch in &self.batches {
            let end = batch
                .first_index
                .checked_add(batch.index_count)
                .ok_or("Compiled detail batch range overflow")?;
            let indices = self
                .indices
                .get(batch.first_index as usize..end as usize)
                .ok_or("Compiled detail batch exceeds the retained index range")?;
            let (triangles, remaining) = indices.as_chunks::<3>();
            if !remaining.is_empty() {
                return Err("Compiled detail batch contains an incomplete triangle".into());
            }
            for triangle in triangles {
                let mut ordinal = None;
                for &index in triangle {
                    let index = usize::try_from(index)
                        .map_err(|_| "Compiled detail index exceeds host bounds")?;
                    let part = self
                        .detail_parts
                        .get(
                            self.detail_parts
                                .partition_point(|part| part.vertices.end <= index),
                        )
                        .filter(|part| part.vertices.contains(&index))
                        .ok_or("Compiled detail triangle has no native record range")?;
                    if ordinal.is_some_and(|ordinal| ordinal != part.ordinal) {
                        return Err("Compiled detail triangle spans multiple native records".into());
                    }
                    ordinal = Some(part.ordinal);
                }
            }
        }
        Ok(())
    }

    pub fn append_compiled_details(
        &mut self,
        details: &Self,
        region: Option<[DVec3; 2]>,
    ) -> Result<(), String> {
        let included = region
            .map(|region| details.compiled_detail_included(|part| part.intersects(region)))
            .transpose()?;
        self.append_compiled_details_included(details, included, None)
    }

    pub fn append_compiled_details_filtered(
        &mut self,
        details: &Self,
        include: impl FnMut(&Part) -> bool,
    ) -> Result<(), String> {
        let included = details.compiled_detail_included(include)?;
        self.append_compiled_details_included(details, Some(included), None)
    }

    pub fn append_compiled_details_faded(
        &mut self,
        details: &Self,
        records: &DetailProps,
        fade: DistanceFade,
        include: impl FnMut(&Part) -> bool,
    ) -> Result<(), String> {
        let included = details.compiled_detail_included(include)?;
        self.append_compiled_details_included(details, Some(included), Some((records, fade)))
    }

    pub fn validate_compiled_detail_fade(&self, records: &DetailProps) -> Result<(), String> {
        self.validate_compiled_detail_layout()?;
        self.compiled_detail_fade_batches(records, None).map(drop)
    }

    fn compiled_detail_fade_batches(
        &self,
        records: &DetailProps,
        included: Option<&[bool]>,
    ) -> Result<FadedBatches, String> {
        if records.props.len() != self.detail_parts.len()
            || records
                .props
                .iter()
                .any(|prop| prop.kind > 3 || !Vec3::from_array(prop.origin).is_finite())
        {
            return Err("Compiled detail fading needs complete finite native placements".into());
        }
        self.check_compiled_detail_capacity(0, 0)?;
        let mut faded = FadedBatches {
            indices: Vec::new(),
            batches: Vec::new(),
            placements: Vec::new(),
        };
        let allocation_error = "Compiled detail fade draw allocation failed";
        faded
            .indices
            .try_reserve_exact(self.indices.len())
            .map_err(|_| allocation_error)?;
        for batch in &self.batches {
            let mut previous_part = None;
            let range =
                batch.first_index as usize..(batch.first_index + batch.index_count) as usize;
            for triangle in self.indices[range].as_chunks::<3>().0 {
                let part_index = self
                    .detail_parts
                    .partition_point(|part| part.vertices.end <= triangle[0] as usize);
                if included.is_some_and(|included| !included[part_index]) {
                    continue;
                }
                if self.indices.len() - faded.indices.len() < triangle.len() {
                    return Err(
                        "Compiled detail fade batches exceed the retained index count".into(),
                    );
                }
                if previous_part != Some(part_index) {
                    faded.batches.try_reserve(1).map_err(|_| allocation_error)?;
                    faded
                        .placements
                        .try_reserve(1)
                        .map_err(|_| allocation_error)?;
                    faded.batches.push(Batch {
                        first_index: faded.indices.len() as u32,
                        index_count: 0,
                        ..*batch
                    });
                    let part = &self.detail_parts[part_index];
                    faded.placements.push(FadePlacement::new(
                        &records.props[part.ordinal],
                        &self.detail_billboards[part.billboards.clone()],
                    )?);
                    previous_part = Some(part_index);
                }
                faded.indices.extend_from_slice(triangle);
                faded.batches.last_mut().unwrap().index_count += 3;
            }
        }
        Ok(faded)
    }

    fn compiled_detail_included(
        &self,
        include: impl FnMut(&Part) -> bool,
    ) -> Result<Vec<bool>, String> {
        let mut included = Vec::new();
        included
            .try_reserve_exact(self.detail_parts.len())
            .map_err(|_| "Compiled detail spatial filter allocation failed")?;
        included.extend(self.detail_parts.iter().map(include));
        Ok(included)
    }

    fn append_compiled_details_included(
        &mut self,
        details: &Self,
        included: Option<Vec<bool>>,
        fade: Option<(&DetailProps, DistanceFade)>,
    ) -> Result<(), String> {
        details.validate_compiled_detail_layout()?;
        if self.compiled_detail_hdr.is_some()
            || !self.compiled_detail_hdr_ordinals.is_empty()
            || self.compiled_detail_hdr_draw_issue.is_some()
            || self.compiled_detail_fade.is_some()
            || !self.detail_model_wire_ranges.is_empty()
        {
            return Err("Compiled details were already appended to the shared scene".into());
        }
        let mut allowed_vertices = Vec::new();
        if let Some(included) = &included {
            if included.len() != details.detail_parts.len() {
                return Err("Compiled detail spatial filter omits native records".into());
            }
            if fade.is_none() {
                allowed_vertices
                    .try_reserve_exact(details.vertices.len())
                    .map_err(|_| "Compiled detail filter allocation failed")?;
                allowed_vertices.resize(details.vertices.len(), false);
                for (part, enabled) in details.detail_parts.iter().zip(included) {
                    if *enabled {
                        allowed_vertices[part.vertices.clone()].fill(true);
                    }
                }
            }
            if !included.iter().any(|enabled| *enabled) {
                return Ok(());
            }
        }
        let faded = fade
            .map(|(records, fade)| {
                details
                    .compiled_detail_fade_batches(records, included.as_deref())
                    .map(|batches| (fade, batches))
            })
            .transpose()?;
        for (existing, extra) in [
            (self.vertices.len(), details.vertices.len()),
            (self.indices.len(), details.indices.len()),
            (self.wire_lines.len(), details.wire_lines.len()),
        ] {
            if existing
                .checked_add(extra)
                .is_none_or(|count| count > u32::MAX as usize)
            {
                return Err("Combined detail scene exceeds renderer index bounds".into());
            }
        }
        self.vertices
            .try_reserve_exact(details.vertices.len())
            .map_err(|_| "Compiled detail vertex allocation failed")?;
        self.indices
            .try_reserve_exact(details.indices.len())
            .map_err(|_| "Compiled detail index allocation failed")?;
        self.batches
            .try_reserve_exact(
                faded
                    .as_ref()
                    .map_or(details.batches.len(), |(_, faded)| faded.batches.len()),
            )
            .map_err(|_| "Compiled detail batch allocation failed")?;
        self.wire_lines
            .try_reserve_exact(details.wire_lines.len())
            .map_err(|_| "Compiled detail line allocation failed")?;
        self.detail_billboards
            .try_reserve_exact(details.detail_billboards.len())
            .map_err(|_| "Compiled detail billboard allocation failed")?;
        let facing_models = details
            .detail_parts
            .iter()
            .filter(|part| ModelWireRange::from_part(details, part).is_some())
            .count();
        if facing_models != 0
            && details
                .compiled_detail_bytes()
                .checked_add(facing_models * size_of::<ModelWireRange>())
                .is_none_or(|bytes| bytes > MAX_BYTES)
        {
            return Err("Compiled detail geometry and facing model wires exceed 32 MiB".into());
        }
        self.detail_model_wire_ranges
            .try_reserve_exact(facing_models)
            .map_err(|_| "Compiled detail facing model wire allocation failed")?;
        let mut hdr_ordinals = Vec::new();
        let hdr_required = details
            .detail_parts
            .iter()
            .enumerate()
            .any(|(index, part)| {
                !part.vertices.is_empty()
                    && included.as_ref().is_none_or(|included| included[index])
            });
        let mut hdr_draw_issue = details
            .compiled_detail_hdr_draw_issue
            .filter(|_| hdr_required);
        if details.compiled_detail_hdr.is_some() && hdr_required && hdr_draw_issue.is_none() {
            if hdr_ordinals
                .try_reserve_exact(details.detail_parts.len())
                .is_err()
            {
                hdr_draw_issue = Some(HdrRadianceTableIssue::Allocation);
            } else if hdr_ordinals.capacity() > source_formats::bsp::MAX_DETAIL_PROPS {
                hdr_ordinals = Vec::new();
                hdr_draw_issue = Some(HdrRadianceTableIssue::SizeOverflow);
            }
            for (index, part) in details.detail_parts.iter().enumerate() {
                if hdr_draw_issue.is_none()
                    && !part.vertices.is_empty()
                    && included.as_ref().is_none_or(|included| included[index])
                {
                    hdr_ordinals.push(part.ordinal as u32);
                }
            }
        }
        let first_vertex = self.vertices.len() as u32;
        self.vertices.extend_from_slice(&details.vertices);
        if let Some((fade, faded)) = faded {
            let first_index = self.indices.len() as u32;
            self.indices
                .extend(faded.indices.into_iter().map(|index| first_vertex + index));
            self.compiled_detail_fade = Some(FadeDraws {
                fade,
                first_batch: self.batches.len(),
                placements: faded.placements,
            });
            self.batches
                .extend(faded.batches.into_iter().map(|batch| Batch {
                    first_index: first_index + batch.first_index,
                    ..batch
                }));
        } else if included.is_some() {
            for batch in &details.batches {
                let first_index = self.indices.len() as u32;
                let range =
                    batch.first_index as usize..(batch.first_index + batch.index_count) as usize;
                for triangle in details.indices[range].as_chunks::<3>().0 {
                    if triangle
                        .iter()
                        .all(|index| allowed_vertices[*index as usize])
                    {
                        self.indices
                            .extend(triangle.iter().map(|index| first_vertex + index));
                    }
                }
                let index_count = self.indices.len() as u32 - first_index;
                if index_count != 0 {
                    self.batches.push(Batch {
                        first_index,
                        index_count,
                        ..*batch
                    });
                }
            }
        } else {
            let first_index = self.indices.len() as u32;
            self.indices
                .extend(details.indices.iter().map(|index| first_vertex + index));
            self.batches
                .extend(details.batches.iter().map(|batch| Batch {
                    first_index: first_index + batch.first_index,
                    ..*batch
                }));
        }
        for (index, part) in details.detail_parts.iter().enumerate() {
            if included.as_ref().is_some_and(|included| !included[index]) {
                continue;
            }
            if let Some(wires) = ModelWireRange::from_part(details, part) {
                self.detail_model_wire_ranges.push(wires);
            } else {
                self.wire_lines
                    .extend_from_slice(&details.wire_lines[part.wires.clone()]);
            }
            self.detail_billboards
                .extend_from_slice(&details.detail_billboards[part.billboards.clone()]);
            if included.is_some() {
                self.mins = self.mins.min(part.bounds[0].as_vec3());
                self.maxs = self.maxs.max(part.bounds[1].as_vec3());
            }
        }
        for facing in &mut self.detail_model_wire_ranges {
            let start = self.wire_lines.len();
            self.wire_lines
                .extend_from_slice(&details.wire_lines[facing.lines.clone()]);
            facing.lines = start..self.wire_lines.len();
        }
        if included.is_none() && !details.vertices.is_empty() {
            self.mins = self.mins.min(details.mins);
            self.maxs = self.maxs.max(details.maxs);
        }
        self.compiled_detail_hdr = details.compiled_detail_hdr.clone();
        self.compiled_detail_hdr_ordinals = hdr_ordinals;
        self.compiled_detail_hdr_draw_issue = hdr_draw_issue;
        Ok(())
    }
}
