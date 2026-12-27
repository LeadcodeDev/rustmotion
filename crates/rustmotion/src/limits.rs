use crate::error::{Result, RustmotionError};
use crate::schema::ResolvedScenario;

pub const MAX_VIDEO_DIMENSION: u32 = 16_384;

pub const MAX_FPS: u32 = 1_000;

pub const MAX_TOTAL_FRAMES: f64 = 1_000_000.0;

fn refuse(
    field: &str,
    value: impl std::fmt::Display,
    limit: impl std::fmt::Display,
) -> RustmotionError {
    RustmotionError::Generic(format!(
        "scenario limit exceeded: {field} is {value}, the limit is {limit}"
    ))
}

pub fn check_resolved_limits(scenario: &ResolvedScenario) -> Result<()> {
    let video = &scenario.video;
    if video.width > MAX_VIDEO_DIMENSION {
        return Err(refuse("video.width", video.width, MAX_VIDEO_DIMENSION));
    }
    if video.height > MAX_VIDEO_DIMENSION {
        return Err(refuse("video.height", video.height, MAX_VIDEO_DIMENSION));
    }
    if video.fps > MAX_FPS {
        return Err(refuse("video.fps", video.fps, MAX_FPS));
    }

    let mut total_frames = 0.0f64;
    for (view_index, view) in scenario.views.iter().enumerate() {
        for (scene_index, scene) in view.scenes.iter().enumerate() {
            if !scene.duration.is_finite() {
                return Err(refuse(
                    &format!("views[{view_index}].scenes[{scene_index}].duration"),
                    scene.duration,
                    "a finite number",
                ));
            }
            total_frames += scene.duration.max(0.0) * f64::from(video.fps);
        }
    }
    if total_frames > MAX_TOTAL_FRAMES {
        return Err(refuse(
            "total frames (sum of scene duration * fps)",
            format!("{total_frames:.3e}"),
            format!("{MAX_TOTAL_FRAMES:.0}"),
        ));
    }
    Ok(())
}
