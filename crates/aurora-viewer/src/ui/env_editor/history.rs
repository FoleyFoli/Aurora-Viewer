//! Fixed-sky undo stores native documents. A picker preview is a transaction
//! on one texture, so cancelling it also preserves other edits made while open.
use super::{SettingsDoc, TexSlot};
use aurora_llsd::Llsd;
use std::collections::VecDeque;
use uuid::Uuid;

#[derive(Default)]
pub(super) struct FixedHistory {
    clean: Option<SettingsDoc>,
    steps: VecDeque<SettingsDoc>,
    gesture: bool,
    preview: Option<ImagePreview>,
}

struct ImagePreview {
    key: &'static str,
    id: Uuid,
    raw: Option<Llsd>,
}

impl TexSlot {
    fn sky_key(self) -> Option<&'static str> {
        Some(match self {
            Self::Sun => "sun_id",
            Self::Moon => "moon_id",
            Self::Cloud => "cloud_id",
            Self::Rainbow => "rainbow_id",
            Self::Halo => "halo_id",
            Self::Normal => return None,
        })
    }
}
impl ImagePreview {
    fn before(&self, doc: &SettingsDoc) -> SettingsDoc {
        let mut map = doc.llsd_ref().clone();
        let Llsd::Map(fields) = &mut map else {
            unreachable!("settings document is a map")
        };
        if let Some(raw) = &self.raw {
            fields.insert(self.key.to_owned(), raw.clone());
        } else {
            fields.remove(self.key);
        }
        SettingsDoc::from_llsd(map).expect("restoring one image preserves the sky type")
    }
}

impl FixedHistory {
    pub(super) fn activate(&mut self, doc: &SettingsDoc) {
        self.clean.get_or_insert_with(|| doc.clone());
    }
    pub(super) fn can_undo(&self) -> bool {
        !self.steps.is_empty()
    }
    fn push(&mut self, doc: SettingsDoc) {
        if self.steps.back() == Some(&doc) {
            return;
        }
        if self.steps.len() == 32 {
            self.steps.pop_front();
        }
        self.steps.push_back(doc);
    }
    pub(super) fn checkpoint(&mut self, doc: &SettingsDoc) {
        if self.clean.is_some() {
            self.push(self.preview.as_ref().map_or_else(|| doc.clone(), |preview| preview.before(doc)));
        }
    }
    pub(super) fn sky_edit(&mut self, doc: &SettingsDoc, pointer_down: bool) {
        if !self.gesture {
            self.checkpoint(doc);
        }
        self.gesture = pointer_down;
    }
    pub(super) fn stop_gesture(&mut self) {
        self.gesture = false;
    }
    pub(super) fn begin_image(&mut self, slot: TexSlot, id: Uuid, doc: &SettingsDoc) {
        if let Some(key) = slot.sky_key() {
            self.preview = Some(ImagePreview {
                key,
                id,
                raw: doc.llsd_ref().as_map().and_then(|m| m.get(key)).cloned(),
            });
        }
    }
    pub(super) fn before_live_image<'a>(&self, doc: &'a SettingsDoc) -> std::borrow::Cow<'a, SettingsDoc> {
        match &self.preview {
            Some(p) => std::borrow::Cow::Owned(p.before(doc)),
            None => std::borrow::Cow::Borrowed(doc),
        }
    }
    pub(super) fn finish_image(&mut self, doc: &mut SettingsDoc) -> bool {
        if let Some(p) = self.preview.take() {
            let old = p.before(doc);
            let current = doc.llsd_ref();
            let same = match current.as_map().and_then(|m| m.get(p.key)) {
                None => p.raw.is_none(),
                Some(v) => v.as_uuid() == p.id,
            };
            if same {
                let restored = *doc != old;
                *doc = old;
                return restored;
            } else if self.clean.is_some() {
                self.push(old);
            }
        }
        false
    }
    pub(super) fn take(&mut self) -> Option<SettingsDoc> {
        self.stop_gesture();
        self.steps.pop_back()
    }
    pub(super) fn dirty(&self, doc: &SettingsDoc) -> bool {
        self.clean.as_ref().is_none_or(|v| v != doc)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::eep::SkyFrame;

    #[test]
    fn a_drag_and_a_texture_selection_each_take_one_step() {
        let mut doc = SettingsDoc::snapshot_sky(&SkyFrame::default(), "Test sky");
        let start = doc.clone();
        let mut undo = FixedHistory::default();
        undo.activate(&doc);
        for gamma in [1.25, 1.5, 1.75] {
            undo.sky_edit(&doc, true);
            let before = doc.sky();
            doc.edit_sky(&before, &SkyFrame { gamma, ..before });
        }
        undo.stop_gesture();
        let first = doc.clone();
        undo.begin_image(TexSlot::Moon, doc.sky().moon_id, &doc);
        for id in [Uuid::from_u128(4), Uuid::from_u128(5)] {
            let before = doc.sky();
            doc.edit_sky(&before, &SkyFrame { moon_id: id, ..before });
        }
        undo.finish_image(&mut doc);
        assert_eq!(undo.take(), Some(first));
        assert_eq!(undo.take(), Some(start));
        assert!(!undo.can_undo());
    }

    #[test]
    fn cancelling_a_preview_restores_an_omitted_image_without_erasing_other_edits() {
        let mut doc = SettingsDoc::from_llsd(aurora_llsd::llsd_map! {"type"=>"sky","name"=>"Classic"}).unwrap();
        let initial = doc.clone();
        let mut undo = FixedHistory::default();
        undo.activate(&doc);
        let original = doc.sky();
        undo.begin_image(TexSlot::Halo, original.halo_id, &doc);
        doc.edit_sky(
            &original,
            &SkyFrame {
                halo_id: Uuid::from_u128(3),
                ..original
            },
        );
        undo.sky_edit(&doc, false);
        let preview = doc.sky();
        doc.edit_sky(&preview, &SkyFrame { gamma: 1.5, ..preview });
        let changed = doc.sky();
        doc.edit_sky(
            &changed,
            &SkyFrame {
                halo_id: original.halo_id,
                ..changed
            },
        );
        undo.finish_image(&mut doc);
        assert!(!doc.llsd_ref().has("halo_id"));
        assert_eq!(doc.sky().gamma, 1.5);
        assert_eq!(undo.take(), Some(initial));
        assert!(!undo.can_undo());
    }
}
