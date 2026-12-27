use std::io;

use serde::{Deserialize, Serialize};
use source_formats::bsp::{Bsp, PakLimits, lump};

use crate::util::{self, invalid};
use crate::{CaptureChannel, CaptureObserver};

const EYE_HEIGHT: f32 = 64.0;
const WORLD_LIMIT: f32 = 16_384.0;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ViewProfile {
    pub map_name: String,
    pub channel: CaptureChannel,
    pub position: [f32; 3],
    pub pitch: f32,
    pub yaw: f32,
    pub vertical_fov: f32,
}

impl ViewProfile {
    pub fn validate(&self) -> io::Result<()> {
        if !self.position.iter().all(|v| v.abs() <= WORLD_LIMIT)
            || self.position[2] - EYE_HEIGHT < -WORLD_LIMIT
            || !(-89.0..=89.0).contains(&self.pitch)
            || !self.yaw.is_finite()
            || !(10.0..=150.0).contains(&self.vertical_fov)
        {
            return Err(invalid(
                "Native view needs an eye and standing origin (64 units lower) within ±16384, pitch within ±89°, finite yaw and a vertical FOV of 10–150°",
            ));
        }
        if self.base_fov() > 90 {
            return Err(invalid(
                "CS:S limits the 4:3 horizontal field of view to 90°. Set the vertical field of view to 73.74° or less",
            ));
        }
        Ok(())
    }

    pub fn stage(&self, bytes: &[u8], observer: &mut dyn CaptureObserver) -> io::Result<Vec<u8>> {
        let mut bsp = Bsp::parse_bounded(bytes, util::MAX_BSP, 1024)?;
        crate::adapter::add_controller(&mut bsp, self.channel)?;
        if !bsp.entities()?.lines().any(|line| {
            line.trim()
                .eq_ignore_ascii_case(r#""classname" "info_player_terrorist""#)
        }) {
            return Err(invalid(
                "Native view requires an info_player_terrorist spawn in the compiled map",
            ));
        }
        if self.channel == CaptureChannel::Ldr && bsp.lump(lump::LIGHTING).data.is_empty() {
            return Err(invalid(
                "Native LDR view requires baked LDR lighting. Compile with Direct LDR or Direct LDR + HDR",
            ));
        }
        let pak = bsp.pak_data_controlled(PakLimits::default(), &mut || observer.checkpoint())?;
        for entry in pak.entries {
            let name = entry.name.to_ascii_lowercase();
            if name.starts_with("cfg/")
                || name.starts_with("scripts/vscripts/")
                || name.ends_with(".nut")
                || name.ends_with(".cfg")
                || name.ends_with(".rc")
            {
                return Err(invalid(format!(
                    "Native view cannot load packed script or configuration {}",
                    entry.name
                )));
            }
        }
        Ok(bsp.to_bytes())
    }

    fn base_fov(&self) -> u16 {
        // Source takes an integral horizontal FOV at 4:3, then adjusts for widescreen.
        let half = self.vertical_fov.to_radians() * 0.5;
        (2.0 * (half.tan() * (4.0 / 3.0)).atan().to_degrees()).round() as u16
    }

    pub fn camera_commands(&self) -> String {
        let [x, y, z] = self.position;
        format!(
            "hideconsole; fov {}; setpos {x} {y} {}; setang {} {} 0; ",
            self.base_fov(),
            z - EYE_HEIGHT,
            self.pitch,
            self.yaw % 360.0
        )
    }

    pub fn check_camera(&self, text: &str) -> io::Result<()> {
        let view = text
            .lines()
            .rev()
            .find_map(|line| line.strip_prefix("setpos "))
            .and_then(|line| line.split_once(';'))
            .and_then(|(eye, angle)| angle.trim_start().strip_prefix("setang ").map(|a| (eye, a)))
            .ok_or_else(|| invalid("CS:S did not return the native camera position and angles"))?;
        let actual = view
            .0
            .split_whitespace()
            .chain(view.1.split_whitespace())
            .map(str::parse::<f32>)
            .collect::<Result<Vec<_>, _>>()
            .map_err(io::Error::other)?;
        let expected_angles = [self.pitch, self.yaw % 360.0, 0.0];
        if actual.len() != 6
            || !actual[..3]
                .iter()
                .zip(self.position)
                .all(|(a, b)| (a - b).abs() <= 1.0 / 32.0)
            || !actual[3..].iter().zip(expected_angles).all(|(a, b)| {
                ((a - b + 180.0).rem_euclid(360.0) - 180.0).abs() <= 360.0 / 65536.0 + 0.0001
            })
        {
            return Err(invalid(format!(
                "CS:S camera moved from the requested eye {:?} and angles {expected_angles:?} to {actual:?}. Check for map triggers or a blocked camera",
                self.position
            )));
        }
        let fov = text
            .lines()
            .rev()
            .find_map(|line| line.strip_prefix("\"fov\" is \""))
            .and_then(|value| value.strip_suffix('"'))
            .and_then(|value| value.parse::<u16>().ok())
            .ok_or_else(|| invalid("CS:S did not return the native field of view"))?;
        if fov != self.base_fov() {
            return Err(invalid(format!(
                "CS:S returned a base FOV of {fov}°. Requested {}°",
                self.base_fov()
            )));
        }
        Ok(())
    }
}
