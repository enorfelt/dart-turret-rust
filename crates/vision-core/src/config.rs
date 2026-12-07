#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VisionConfig {
    pub min_face_score: f32,
    pub min_person_score: f32,
    pub track_iou: f32,
    pub track_max_misses: u8,
    pub match_similarity: f32,
    pub match_margin: f32,
    pub target_confirmations: u8,
    pub recheck_ms: u32,
    pub enroll_samples: u8,
    pub enroll_timeout_ms: u32,
    pub fast_search_px: u16,
    pub fast_max_mad: u8,
    pub fast_distinct_ratio: f32,
    pub fast_max_misses: u8,
    pub fast_template_max_px: u16,
    pub fast_template_min_px: u16,
    pub fast_max_correction: f32,
    pub fast_box_follow: f32,
    pub fast_adopt_iou: f32,
    pub fast_unconfirmed_ms: u16,
    pub view_bottom_fraction: f32,
}

impl VisionConfig {
    pub const DEFAULT: Self = Self {
        min_face_score: 0.5,
        min_person_score: 0.5,
        track_iou: 0.1,
        track_max_misses: 5,
        match_similarity: 0.5,
        match_margin: 0.1,
        target_confirmations: 3,
        recheck_ms: 1_000,
        enroll_samples: 3,
        enroll_timeout_ms: 10_000,
        fast_search_px: 8,
        fast_max_mad: 20,
        fast_distinct_ratio: 0.8,
        fast_max_misses: 5,
        fast_template_max_px: 16,
        fast_template_min_px: 6,
        fast_max_correction: 1.0,
        fast_box_follow: 0.3,
        fast_adopt_iou: 0.3,
        fast_unconfirmed_ms: 1000,
        view_bottom_fraction: 0.73,
    };
}

impl Default for VisionConfig {
    fn default() -> Self {
        Self::DEFAULT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn people_need_half_confidence_by_default() {
        assert_eq!(VisionConfig::default().min_person_score, 0.5);
    }
}
