use super::{Frame, Session};

impl Session {
    /// Repeat signed coverage when available. During partial shape catch-up,
    /// return an unsequenced keepalive that makes no coverage claim.
    #[must_use]
    pub fn heartbeat(&mut self) -> Frame {
        self.heartbeat_checked().unwrap_or_else(|| Frame {
            event: "quipu.heartbeat",
            data: "{}".into(),
        })
    }

    /// A signed heartbeat: the last coverage again, so an idle follower keeps
    /// proving completeness. Never a freshness proof. With shapes, wait until
    /// a complete snapshot covers every transaction already sent.
    #[must_use]
    pub fn heartbeat_checked(&mut self) -> Option<Frame> {
        if self.shapes
            && (self.shapes_revision.is_none() || self.coverage.is_none_or(|w| w < self.cursor))
        {
            return None;
        }
        let watermark = self.coverage.unwrap_or(self.cursor);
        Some(self.coverage_frame(watermark, None, None, None))
    }
}
