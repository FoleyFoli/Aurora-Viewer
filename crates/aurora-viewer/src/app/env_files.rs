//! Desktop interchange uses the same native EEP maps as inventory. The disk
//! chooser and filesystem work run off the render thread.
use super::App;
use crate::ui::env_day_editor::DayContext;
use crate::world::{
    eep,
    env_day_edit::DayDoc,
    env_edit::{Rights, SettingsDoc, legacy_preset_name, source_flags},
    env_select::SettingsKind,
    inventory::asset_ids::AssetIds,
    outfit_backup,
};
use aurora_llsd::Llsd;
use std::{
    fs,
    io::{self, Write},
    path::Path,
    sync::mpsc::{self, Receiver, TryRecvError},
};
use uuid::Uuid;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Target {
    Sky,
    Day,
    Key,
}

enum Document {
    Sky(SettingsDoc),
    Day(DayDoc),
}

// A chooser can stay open while a new inventory asset arrives or playback
// moves the key. Only the document and key that requested the import own it.
#[derive(PartialEq)]
enum Destination {
    Sky(Option<Uuid>, SettingsDoc),
    Day(Option<Uuid>, DayContext, DayDoc, Option<(usize, usize, f32)>),
}

enum FileResult {
    Imported(Document),
    Exported,
}

pub(super) struct Pending {
    target: Target,
    destination: Option<Destination>,
    result: Receiver<Option<Result<FileResult, String>>>,
}

fn read_document(path: &Path, target: Target) -> Result<Document, String> {
    let data = fs::read(path).map_err(|e| e.to_string())?;
    let name = path.file_stem().unwrap_or_default().to_string_lossy();
    let invalid = || aurora_i18n::tr!("ui-eep-wrong-file").to_owned();
    let map = aurora_llsd::from_xml(&data).map_err(|_| invalid())?;
    if !map.has("type") {
        return if target == Target::Day {
            super::env_apply::import_legacy_day_file(path, &data).map(Document::Day)
        } else {
            SettingsDoc::import_legacy_sky(&data, &legacy_preset_name(&name))
                .map(Document::Sky)
                .ok_or_else(invalid)
        };
    }
    if target == Target::Day {
        if map["type"].as_str() != "daycycle" || !map["frames"].is_map() || !(2..=5).contains(&map["tracks"].as_array().len()) {
            return Err(invalid());
        }
        // The editor can only author embedded sky frames. Refuse a broken or
        // externally referenced sky track instead of silently dropping keys.
        for track in map["tracks"].as_array().iter().skip(1) {
            if !track.is_array() {
                return Err(invalid());
            }
            let mut positions = Vec::new();
            for key in track.as_array() {
                let time = key["key_keyframe"].as_f32();
                let frame = &map["frames"][key["key_name"].as_str()];
                if !matches!(key["key_keyframe"], Llsd::Real(_) | Llsd::Integer(_))
                    || !(0.0..=1.0).contains(&time)
                    || positions.contains(&time)
                    || !frame.is_map()
                    || (frame.has("type") && frame["type"].as_str() != "sky")
                {
                    return Err(invalid());
                }
                positions.push(time);
            }
        }
        let mut doc = DayDoc::from_llsd(map).ok_or_else(invalid)?;
        if doc.tracks[1].is_empty() {
            return Err(invalid());
        }
        if doc.name().is_empty() {
            doc.set_name(&name);
        }
        Ok(Document::Day(doc))
    } else {
        let mut doc = SettingsDoc::from_llsd(map)
            .filter(|doc| doc.kind() == SettingsKind::Sky)
            .ok_or_else(invalid)?;
        if doc.name().is_empty() {
            doc.set_name(&name);
        }
        Ok(Document::Sky(doc))
    }
}

fn replace_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let temp = path.with_file_name(format!(".aurora-{}.tmp", Uuid::new_v4()));
    let mut file = fs::OpenOptions::new().create_new(true).write(true).open(&temp)?;
    let result = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

// LLViewerInventoryItem::getIsFullPerm and LLTextureCtrl protect asset IDs
// on disk. Keep identical XML on success, including native/unknown source
// fields. Refuse the whole export if an embedded ID cannot travel.
fn portable_map(value: &Llsd, allowed: &impl Fn(&Uuid) -> bool) -> bool {
    match value {
        Llsd::Uuid(id) => allowed(id),
        Llsd::String(s) | Llsd::Uri(s) => Uuid::parse_str(s).map_or(true, |id| allowed(&id)),
        Llsd::Array(values) => values.iter().all(|v| portable_map(v, allowed)),
        Llsd::Map(fields) => fields.iter().all(|(k, v)| {
            // key_name identifies an inline frame. An asset may legally use
            // a UUID-shaped string for that local name.
            if k == "key_name" && fields.contains_key("key_keyframe") {
                return true;
            }
            if k == "frames"
                && fields.get("type").is_some_and(|v| v.as_str() == "daycycle")
                && let Llsd::Map(frames) = v
            {
                return frames.values().all(|frame| portable_map(frame, allowed));
            }
            Uuid::parse_str(k).map_or(true, |id| allowed(&id)) && portable_map(v, allowed)
        }),
        _ => true,
    }
}

impl App {
    fn eep_destination(&self, target: Target) -> Option<Destination> {
        if target == Target::Sky {
            let e = &self.env_editor;
            if !e.open || e.kind != Some(SettingsKind::Sky) || e.loading.is_some() || e.saving.is_some() {
                return None;
            }
            return Some(Destination::Sky(e.item, e.doc.clone()?));
        }
        let e = &self.day_editor;
        if !e.open || e.loading.is_some() || e.saving.is_some() {
            return None;
        }
        let key = if target == Target::Key {
            if e.track == 0 {
                return None;
            }
            Some((e.track, e.selected?, e.pos))
        } else {
            None
        };
        Some(Destination::Day(e.item, e.context, e.doc.clone()?, key))
    }

    fn eep_file_message(&mut self, target: Target, message: String, error: bool) {
        if target == Target::Sky {
            self.env_editor.message = Some((message, error));
        } else {
            self.day_editor.message = Some((message, error));
        }
    }

    pub(super) fn choose_eep_import(&mut self, target: Target) {
        let Some(destination) = self.eep_destination(target) else { return };
        let editable = if target == Target::Sky {
            self.env_editor.rights.modify
        } else {
            self.day_editor.rights.modify
        };
        if self.env_file.is_some() || !editable {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.env_file = Some(Pending {
            target,
            destination: Some(destination),
            result: rx,
        });
        std::thread::spawn(move || {
            let title = if target == Target::Day {
                aurora_i18n::tr!("ui-eep-import-day")
            } else {
                aurora_i18n::tr!("ui-eep-import-sky")
            };
            let result = rfd::FileDialog::new()
                .set_title(title)
                .add_filter("XML", &["xml"])
                .pick_file()
                .map(|path| read_document(&path, target).map(FileResult::Imported));
            let _ = tx.send(result);
        });
    }

    pub(super) fn choose_eep_export(&mut self, target: Target) {
        if self.env_file.is_some() {
            return;
        }
        let (map, name, access) = if target == Target::Sky {
            let Some(doc) = &self.env_editor.doc else { return };
            if doc.kind() != SettingsKind::Sky {
                return;
            }
            (
                doc.llsd_ref().clone(),
                doc.name().to_owned(),
                self.env_editor.rights == Rights::FREE && Rights::from_flags(doc.flags()) == Rights::FREE,
            )
        } else {
            let e = &self.day_editor;
            let Some(doc) = &e.doc else { return };
            let access = e.rights == Rights::FREE && Rights::from_flags(doc.source_flags()) == Rights::FREE;
            if target == Target::Day {
                (doc.to_llsd(), doc.name().to_owned(), access)
            } else {
                let Some(i) = e.selected.filter(|_| e.track > 0) else { return };
                let Some(mut key) = doc.frame_doc(e.track, i) else { return };
                let minutes = (doc.tracks[e.track][i].0 * 1440.0).round() as u32 % 1440;
                let name = format!("{} {:02}-{:02}", doc.name(), minutes / 60, minutes % 60);
                key.set_name(&name);
                (key.into_llsd(), name, access)
            }
        };
        let ids = AssetIds::diagnostics(&self.world);
        let known = [
            eep::DEFAULT_CLOUD_ID,
            eep::DEFAULT_MOON_ID,
            eep::DEFAULT_RAINBOW_ID,
            eep::DEFAULT_HALO_ID,
            eep::DEFAULT_BLOOM_ID,
            eep::DEFAULT_WATER_NORMAL,
        ];
        if !access
            || Rights::from_flags(source_flags(&map)) != Rights::FREE
            || !portable_map(&map, &|id| known.contains(id) || ids.shown(id))
        {
            self.eep_file_message(target, aurora_i18n::tr!("ui-eep-export-rights").into(), true);
            return;
        }
        let ok = match target {
            Target::Sky => self.env_editor_settings_ok(),
            Target::Day => self.day_editor_settings_ok(),
            Target::Key => {
                if let Some(field) =
                    crate::world::env_apply::local_texture(&map, false, &|id| !id.is_nil() && self.world.local_assets.contains_key(&id))
                {
                    self.eep_file_message(target, aurora_i18n::tr!("ui-env-apply-local-fixed", field = field.label()), true);
                    false
                } else {
                    true
                }
            }
        };
        if !ok {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.env_file = Some(Pending {
            target,
            destination: None,
            result: rx,
        });
        std::thread::spawn(move || {
            let day = target == Target::Day;
            let title = if day {
                aurora_i18n::tr!("ui-eep-export-day")
            } else {
                aurora_i18n::tr!("ui-eep-export-sky")
            };
            let kind = if day { "daycycle" } else { "sky" };
            let stem = outfit_backup::file_stem(&name, kind);
            let chosen = rfd::FileDialog::new()
                .set_title(title)
                .add_filter("XML", &["xml"])
                .set_file_name(format!("{stem}.{kind}.xml"))
                .save_file();
            let result = chosen.map(|mut path| {
                if path.extension().is_none() {
                    path.set_extension("xml");
                }
                replace_file(&path, &aurora_llsd::to_xml(&map))
                    .map(|()| FileResult::Exported)
                    .map_err(|e| e.to_string())
            });
            let _ = tx.send(result);
        });
    }

    pub(super) fn poll_eep_file(&mut self) {
        let Some(p) = &self.env_file else { return };
        let result = match p.result.try_recv() {
            Ok(r) => r,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => None,
        };
        let pending = self.env_file.take().unwrap();
        let target = pending.target;
        let Some(result) = result else { return };
        if let Some(dest) = pending.destination
            && self.eep_destination(target).as_ref() != Some(&dest)
        {
            self.eep_file_message(target, aurora_i18n::tr!("ui-eep-import-changed").into(), true);
            return;
        }
        match result {
            Err(msg) => self.eep_file_message(target, msg, true),
            Ok(FileResult::Exported) => self.eep_file_message(target, aurora_i18n::tr!("ui-eep-file-exported").into(), false),
            Ok(FileResult::Imported(Document::Day(d))) => {
                self.day_editor.imported(d);
                self.show_day_edit();
            }
            Ok(FileResult::Imported(Document::Sky(s))) if target == Target::Key => {
                if Rights::from_flags(s.flags()) != Rights::FREE {
                    self.eep_file_message(target, aurora_i18n::tr!("ui-eep-key-rights").into(), true);
                } else if self.day_editor.rights.modify && self.day_editor.replace_selected_sky(&s) {
                    self.show_day_edit();
                }
            }
            Ok(FileResult::Imported(Document::Sky(s))) => {
                let rights = Rights::of_source(Some(s.flags()));
                self.env_editor.start(s, None, rights);
                self.env_editor.dirty = true;
                self.show_env_edit();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aurora_llsd::llsd_map;
    #[test]
    fn xml_round_trip_uses_native_document_and_replacement_is_complete() {
        let dir = std::env::temp_dir().join(format!("aurora-eep-test-{}", Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("cycle.xml");
        let doc = DayDoc::temperate_equinox();
        replace_file(&path, b"existing file").unwrap();
        replace_file(&path, &aurora_llsd::to_xml(&doc.to_llsd())).unwrap();
        let Document::Day(day) = read_document(&path, Target::Day).unwrap() else {
            panic!("expected a day")
        };
        assert_eq!(day.tracks, doc.tracks);
        assert!(read_document(&path, Target::Sky).is_err());
        let mut sky = day.frame_doc(1, 0).unwrap();
        sky.set_name("Dawn");
        replace_file(&path, &aurora_llsd::to_xml(sky.llsd_ref())).unwrap();
        let Document::Sky(key) = read_document(&path, Target::Key).unwrap() else {
            panic!("expected a sky")
        };
        assert_eq!(key, sky);
        assert!(read_document(&path, Target::Day).is_err());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn export_checks_native_ids_but_allows_a_uuid_shaped_frame_name() {
        let id = Uuid::from_u128(87);
        let name = id.to_string();
        let mut frames = Llsd::new_map();
        frames.insert(&name, llsd_map! {"type"=>"sky","gamma"=>1.25});
        let mut day = llsd_map! {"type"=>"daycycle","frames"=>frames,"tracks"=>Llsd::Array(vec![Llsd::Array(vec![
            llsd_map!{"key_keyframe"=>0.25,"key_name"=>name.clone()}
        ])])};
        assert!(portable_map(&day, &|_| false));
        day.insert("unknown_native_reference", id);
        assert!(!portable_map(&day, &|_| false));
        assert!(portable_map(&day, &|allowed| *allowed == id));
        assert!(!portable_map(&llsd_map! {"cloud_id"=>name}, &|_| false));
    }
}
