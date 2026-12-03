// Original copyright notices of the code this file ports or follows, from the
// Second Life viewer and Firestorm sources (indra/):
//   newview/fsareasearch.cpp, newview/fsareasearch.h
//     Copyright (c) 2012 Techwolf Lupindo
//     originally LGPL 2.1 only
// Firestorm's changes to these sources: Copyright (C) The Phoenix Firestorm
// Project, Inc. Translated to Rust and modified by the Aurora Viewer
// contributors from October 2026 on (dates in the Git history). LGPL 2.1 code
// is distributed here under GPL-3.0-or-later.
// See NOTICE.md.

//! Individual prim metadata follows FSAreaSearch::requestObjectProperties
//! (indra/newview/fsareasearch.cpp): select then immediately deselect.
//! Keep the user's server-side selection and local manipulators intact.
use super::*;

impl BuildTool {
    /// A new CREATE_SELECTED root may be visible to several cache and Make
    /// Live receipts before any one of them can prove its provenance.
    pub(super) fn request_placement_properties(&mut self, world: &World, id: Uuid, key: ObjKey, now: Instant) {
        const RETRY: Duration = Duration::from_secs(1);
        const LIMIT: usize = 256;
        if self
            .placement_property_requests
            .get(&id)
            .is_some_and(|&(previous, sent)| previous == key && now.saturating_duration_since(sent) < RETRY)
        {
            return;
        }
        if self.placement_property_requests.len() >= LIMIT {
            self.placement_property_requests
                .retain(|_, (_, sent)| now.saturating_duration_since(*sent) < RETRY);
            if self.placement_property_requests.len() >= LIMIT {
                return;
            }
        }
        let commands = self.prim_properties_query(world, key);
        if !commands.is_empty() {
            self.placement_property_requests.insert(id, (key, now));
            self.out.extend(commands);
        }
    }

    pub(crate) fn prim_properties_query(&self, world: &World, key: ObjKey) -> Vec<NetCommand> {
        if !world
            .objects
            .index_of(&key)
            .and_then(|i| world.objects.get(i))
            .is_some_and(|o| !o.is_avatar())
        {
            return Vec::new();
        }
        // Every member's exact name is needed for uniqueness, including the
        // attachment root. Do not depend on a family/hover response for it.
        let mut result = vec![NetCommand::Build(BuildCmd::Select {
            handle: key.region,
            local_ids: vec![key.local_id],
        })];
        let selected = self.wire_ids(world, &self.selection, self.selection_linked);
        if !selected.get(&key.region).is_some_and(|ids| ids.contains(&key.local_id)) {
            result.push(NetCommand::Build(BuildCmd::Deselect {
                handle: key.region,
                local_ids: vec![key.local_id],
            }));
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scene_builder_concurrent_receipts_share_property_requests_and_retry_missing_replies() {
        let (world, mut tool, _) = super::super::selection_tests::seated_fixture(false);
        let object = world.objects.iter().find(|(_, object)| object.key.local_id == 950).unwrap().1;
        let now = Instant::now();
        for i in 0..8 {
            tool.request_placement_properties(&world, object.full_id, object.key, now + Duration::from_millis(i * 40));
        }
        assert_eq!(tool.out.len(), 2, "all receipts share one select/deselect pair");
        tool.request_placement_properties(&world, object.full_id, object.key, now + Duration::from_secs(1));
        assert_eq!(tool.out.len(), 4, "a lost property reply is queried again");
        assert_eq!(tool.placement_property_requests.len(), 1);
        tool.merge_properties(vec![ObjectProps {
            object_id: object.full_id,
            full: false,
            ..Default::default()
        }]);
        assert_eq!(tool.placement_property_requests.len(), 1);
        tool.merge_properties(vec![ObjectProps {
            object_id: object.full_id,
            full: true,
            ..Default::default()
        }]);
        assert!(tool.placement_property_requests.is_empty());
    }

    #[test]
    fn individual_property_reads_preserve_linkset_and_linked_edit_selection() {
        let (mut world, mut tool, mut settings) = super::super::selection_tests::seated_fixture(false);
        let root = world.objects.iter().find(|(_, o)| o.key.local_id == 950).unwrap().0;
        let child = world.objects.iter().find(|(_, o)| o.key.local_id == 951).unwrap().0;
        let key = world.objects.get(child).unwrap().key;
        for linked in [false, true] {
            tool.set_edit_linked(&mut world, &mut settings, linked);
            tool.click_select(&mut world, &settings, Some(if linked { child } else { root }), false);
            let selection = tool.selection.clone();
            let queued = tool.out.len();
            let command = tool.prim_properties_query(&world, key);
            assert!(matches!(&command[..], [NetCommand::Build(BuildCmd::Select { handle, local_ids })]
                if *handle == key.region && local_ids == &[key.local_id]));
            assert_eq!(tool.selection, selection);
            assert_eq!(tool.out.len(), queued, "read must not enqueue an Edit action");
            tool.deselect_all(&world);
            let commands = tool.prim_properties_query(&world, key);
            assert!(matches!(&commands[..], [
                NetCommand::Build(BuildCmd::Select { handle, local_ids: a }),
                NetCommand::Build(BuildCmd::Deselect { handle: other, local_ids: b }),
            ] if *handle == key.region && handle == other && a == &[key.local_id] && a == b));
            assert!(tool.selection.is_empty());
        }
    }

    #[test]
    fn property_reads_include_roots_preserve_selected_roots_and_reject_missing_objects_and_avatars() {
        let (mut world, mut tool, settings) = super::super::selection_tests::seated_fixture(false);
        let index = world.objects.iter().find(|(_, o)| o.key.local_id == 950).unwrap().0;
        let key = world.objects.get(index).unwrap().key;
        assert!(matches!(&tool.prim_properties_query(&world, key)[..], [
            NetCommand::Build(BuildCmd::Select { handle, local_ids: a }),
            NetCommand::Build(BuildCmd::Deselect { handle: other, local_ids: b }),
        ] if *handle == key.region && handle == other && a == &[key.local_id] && a == b));
        tool.click_select(&mut world, &settings, Some(index), false);
        let selection = tool.selection.clone();
        assert!(matches!(&tool.prim_properties_query(&world, key)[..],
            [NetCommand::Build(BuildCmd::Select { local_ids, .. })] if local_ids == &[key.local_id]));
        assert_eq!(tool.selection, selection);
        let avatar = world.objects.iter().find(|(_, o)| o.is_avatar()).unwrap().1;
        assert!(tool.prim_properties_query(&world, avatar.key).is_empty());
        let unknown = ObjKey {
            region: key.region,
            local_id: u32::MAX,
        };
        assert!(tool.prim_properties_query(&world, unknown).is_empty());
    }
}
