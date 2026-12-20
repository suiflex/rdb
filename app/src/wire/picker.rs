//! The connection picker and sidebar groups: selecting a connection into the
//! detail panel, the split-pane tab handlers, collapsing/deleting/renaming
//! groups, the search box, favourites, drag-reorder between groups,
//! disconnect, reconnect, and opening an external link.
//!
//! Split out of `main`; the handler bodies are unchanged.

use std::rc::Rc;

use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::*;

pub(crate) fn wire(window: &MainWindow, state: &AppState, fns: &AppFns) {
    let AppState {
        rt,
        store,
        settings,
        current,
        driver_pool,
        cur_engine,
        collapsed,
        conn_filter,
        raw_nodes,
        expanded_tables,
        loaded_dbs,
        collapsed_categories,
        workspace_tabs,
        active_tab_id,
        active_group1_tab_id,
        current_connection_id,
        connected_ids,
        conn_modal_map,
        connect_handle,
        tab_runs,
        ..
    } = state.clone();
    let AppFns {
        load_editor_text,
        save_active_tab,
        restore_tab,
        save_p1_tab,
        restore_p1_tab,
        ..
    } = fns.clone();

    // ----- connections screen: selection fills the right detail panel -----
    let fill_detail = {
        let weak = window.as_weak();
        let store = store.clone();
        move |idx: i32| {
            let Some(w) = weak.upgrade() else {
                return;
            };
            let store = store.borrow();
            let Some(s) = store.list().get(idx as usize) else {
                w.set_selected_conn(-1);
                return;
            };
            w.set_selected_conn(idx);
            w.set_sel_name(s.name.clone().into());
            w.set_sel_engine(AnyDriver::badge(s.engine).into());
            w.set_sel_color(theme::accent_or_default(s.color.as_deref().unwrap_or("")));
            w.set_sel_has_custom_color(s.color.is_some());
            let label = AnyDriver::label(s.engine);
            let gsub = group_sub_label(s.group.as_deref());
            let sub = if gsub.is_empty() {
                label.to_string()
            } else {
                format!("{label} · {gsub}")
            };
            w.set_sel_sub(sub.into());
            w.set_sel_local(s.local);
            w.set_sel_ssh_enabled(s.ssh_enabled);
            w.set_sel_env_tag_label(theme::env_tag_label(s.env_tag).into());
            w.set_sel_env_tag_color(
                theme::env_tag_color(s.env_tag).unwrap_or_else(|| theme::accent_or_default("")),
            );
            let ssl = match s.sslmode {
                rdb_core::conn::SslMode::Disable => "disable",
                rdb_core::conn::SslMode::Prefer => "prefer",
                rdb_core::conn::SslMode::Require => "require",
            };
            let mut rows = vec![
                KvRow {
                    k: "Host".into(),
                    v: s.host.clone().into(),
                },
                KvRow {
                    k: "Port".into(),
                    v: s.port.to_string().into(),
                },
            ];
            if s.ssh_enabled {
                if let Some(host) = &s.ssh_host {
                    let port = s.ssh_port.unwrap_or(22);
                    let user = s.ssh_user.as_deref().unwrap_or("");
                    rows.push(KvRow {
                        k: "SSH".into(),
                        v: format!("{user}@{host}:{port} ({})", s.ssh_auth_mode.as_str()).into(),
                    });
                }
            }
            if let Some(db) = &s.database {
                rows.push(KvRow {
                    k: "Database".into(),
                    v: db.clone().into(),
                });
            }
            rows.push(KvRow {
                k: "User".into(),
                v: s.user.clone().into(),
            });
            rows.push(KvRow {
                k: "SSL".into(),
                v: ssl.into(),
            });
            if mock::mock_mode() && s.engine == rdb_connstore::Engine::Postgres {
                rows.push(KvRow {
                    k: "Server".into(),
                    v: "PostgreSQL 16.14".into(),
                });
            }
            w.set_sel_rows(ModelRc::from(Rc::new(VecModel::from(rows))));
            let tags: Vec<SharedString> = s.tags.iter().map(|t| t.as_str().into()).collect();
            w.set_sel_tags(ModelRc::from(Rc::new(VecModel::from(tags))));
            let footer = if mock::mock_mode() {
                "Terakhir terhubung · 2 menit lalu · RDB 1.2.0 open source".to_string()
            } else {
                format!("RDB {} open source", env!("CARGO_PKG_VERSION"))
            };
            w.set_sel_footer(footer.into());
        }
    };
    {
        let fill_detail = fill_detail.clone();
        window.on_select_conn(fill_detail);
    }
    // Mock mode boots with the reference selection ("chat bot").
    if mock::mock_mode() {
        let idx = store
            .borrow()
            .list()
            .iter()
            .position(|s| s.name == "chat bot")
            .map(|i| i as i32)
            .unwrap_or(-1);
        fill_detail(idx);
    }

    // RDB_SCREEN e2e harness: see `wire_screen_harness`.
    wire_screen_harness(window, &store, &load_editor_text);

    // Last result view kept in memory so the client-side filter (Feature C)
    // can re-derive the visible rows without re-querying. Arc<Mutex<>> (not Rc)
    // so it can cross into the Send event-loop closure from the query task.

    {
        let restore_p1_tab = restore_p1_tab.clone();
        let save_p1_tab = save_p1_tab.clone();
        let weak = window.as_weak();
        window.on_select_p1_tab(move |index| {
            if let Some(w) = weak.upgrade() {
                save_p1_tab(&w);
                restore_p1_tab(&w, index.max(0) as usize);
            }
        });
    }
    {
        let weak = window.as_weak();
        let workspace_tabs = workspace_tabs.clone();
        let active_tab_id = active_tab_id.clone();
        let active_group1_tab_id = active_group1_tab_id.clone();
        let current_connection_id = current_connection_id.clone();
        let save_p1_tab = save_p1_tab.clone();
        let restore_p1_tab = restore_p1_tab.clone();
        let store = store.clone();
        window.on_new_tab_in_group(move |group| {
            let Some(w) = weak.upgrade() else {
                return;
            };
            if group == 0 {
                w.invoke_new_tab();
                return;
            }
            save_p1_tab(&w);
            let connection = current_connection_id
                .lock()
                .unwrap()
                .clone()
                .unwrap_or_default();
            let badge = connection_badge_info(&store.borrow(), &connection);
            let (id, right_index) = {
                let mut tabs = workspace_tabs.lock().unwrap();
                let number = next_query_slot_number(&tabs, &connection);
                let id = format!("query:{connection}:{number}");
                let mut tab = WorkspaceTab::sql(id.clone(), number);
                tab.group = 1;
                tab.connection_id = (!connection.is_empty()).then(|| connection.clone());
                tab.engine = badge.engine;
                tab.connection_name = badge.name;
                tab.color = badge.color;
                tab.has_custom_color = badge.has_custom_color;
                tabs.push(tab);
                let left = active_tab_id.lock().unwrap().clone();
                set_workspace_tabs(&w, &tabs, left.as_deref());
                save_query_tabs(&w, &tabs, left.as_deref());
                (id, tabs.iter().filter(|tab| tab.group == 1).count() - 1)
            };
            *active_group1_tab_id.lock().unwrap() = Some(id);
            restore_p1_tab(&w, right_index);
        });
    }
    {
        let weak = window.as_weak();
        let tabs = workspace_tabs.clone();
        let save_active_tab = save_active_tab.clone();
        let save_p1_tab = save_p1_tab.clone();
        let restore_tab = restore_tab.clone();
        let restore_p1_tab = restore_p1_tab.clone();
        let active_group1_tab_id = active_group1_tab_id.clone();
        let active_tab_id = active_tab_id.clone();
        window.on_move_tab_group(move |index, target| {
            let Some(w) = weak.upgrade() else {
                return;
            };
            let target = target.clamp(0, 1) as usize;
            save_active_tab(&w);
            save_p1_tab(&w);
            let source = if target == 1 { 0 } else { 1 };
            // Whichever tab was active in each pane before this move, so a
            // split (or moving one back) doesn't jump focus to the first tab
            // in that pane — it only needs to change when the tab that just
            // moved WAS the active one.
            let prev_left = active_tab_id.lock().unwrap().clone();
            let prev_right = active_group1_tab_id.lock().unwrap().clone();
            let moved_id = {
                let mut tabs = tabs.lock().unwrap();
                if source == 0
                    && tabs
                        .iter()
                        .filter(|tab| tab.group == 0 && workspace_tab_visible(&w, tab))
                        .count()
                        == 1
                {
                    return;
                }
                let Some(index) =
                    visible_abs_index_for_group(&w, &tabs, source, index.max(0) as usize)
                else {
                    return;
                };
                let Some(tab) = tabs.get_mut(index) else {
                    return;
                };
                tab.group = target;
                tab.id.clone()
            };
            let (left_index, right_index, left_id, right_id) = {
                let tabs = tabs.lock().unwrap();
                // The pane the tab just landed in follows it; the other pane
                // keeps its previously-active tab if it's still there.
                let left_id = if target == 0 {
                    Some(moved_id.clone())
                } else {
                    prev_left.filter(|id| {
                        tabs.iter()
                            .any(|t| t.group == 0 && workspace_tab_visible(&w, t) && &t.id == id)
                    })
                }
                .or_else(|| {
                    tabs.iter()
                        .find(|t| t.group == 0 && workspace_tab_visible(&w, t))
                        .map(|t| t.id.clone())
                });
                let right_id = if target == 1 {
                    Some(moved_id.clone())
                } else {
                    prev_right.filter(|id| {
                        tabs.iter()
                            .any(|t| t.group == 1 && workspace_tab_visible(&w, t) && &t.id == id)
                    })
                }
                .or_else(|| {
                    tabs.iter()
                        .find(|t| t.group == 1 && workspace_tab_visible(&w, t))
                        .map(|t| t.id.clone())
                });
                let left_index = left_id
                    .as_ref()
                    .and_then(|id| tabs.iter().position(|t| &t.id == id));
                let right_index = right_id.as_ref().and_then(|id| {
                    tabs.iter()
                        .filter(|t| t.group == 1 && workspace_tab_visible(&w, t))
                        .position(|t| &t.id == id)
                });
                set_workspace_tabs(&w, &tabs, left_id.as_deref());
                (left_index, right_index, left_id, right_id)
            };
            *active_tab_id.lock().unwrap() = left_id;
            if let Some(index) = left_index {
                restore_tab(&w, index);
            }
            if let (Some(id), Some(index)) = (right_id, right_index) {
                *active_group1_tab_id.lock().unwrap() = Some(id);
                restore_p1_tab(&w, index);
            } else {
                *active_group1_tab_id.lock().unwrap() = None;
                w.set_p1_active_tab(-1);
            }
        });
    }

    // ----- toggle a sidebar group's collapsed state (Feature A) -----
    {
        let weak = window.as_weak();
        let store = store.clone();
        let collapsed = collapsed.clone();
        let conn_filter = conn_filter.clone();
        let settings = settings.clone();
        let conn_modal_map = conn_modal_map.clone();
        let connected_ids = connected_ids.clone();
        window.on_toggle_group(move |g| {
            let Some(w) = weak.upgrade() else {
                return;
            };
            let g = g.to_string();
            {
                let mut c = collapsed.borrow_mut();
                if !c.remove(&g) {
                    c.insert(g);
                }
            }
            // Persist the new collapsed set (best-effort; a write failure must
            // not break the UI).
            let groups: Vec<String> = collapsed.borrow().iter().cloned().collect();
            let _ = settings
                .borrow_mut()
                .update(|s| s.ui_state.collapsed_groups = groups);
            // In place, so the picker animates the group open/shut.
            update_sidebar_model(
                &w,
                group_conn_items(build_conn_items(
                    &store.borrow(),
                    &collapsed.borrow(),
                    &conn_filter.borrow(),
                    &connected_ids.lock().unwrap(),
                )),
            );
            // Keep the ⌘O modal in sync too, whichever surface triggered this.
            if w.get_conn_modal_open() {
                fill_conn_modal(
                    &w,
                    &store.borrow(),
                    &collapsed.borrow(),
                    &connected_ids,
                    &conn_modal_map,
                );
            }
        });
    }

    // ----- delete a group: its connections + descendant subfolders promote
    // one level up (a top-level folder's members fall back to Ungrouped,
    // same as before nesting existed) -----
    {
        let weak = window.as_weak();
        let store = store.clone();
        let collapsed = collapsed.clone();
        let conn_filter = conn_filter.clone();
        let settings = settings.clone();
        let connected_ids = connected_ids.clone();
        window.on_group_delete(move |g| {
            let Some(w) = weak.upgrade() else {
                return;
            };
            let g = g.to_string();
            {
                let mut st = store.borrow_mut();
                let members: Vec<(String, String)> = st
                    .list()
                    .iter()
                    .filter_map(|s| {
                        let grp = s.group.as_deref()?;
                        rdb_connstore::is_descendant(grp, &g)
                            .then(|| (s.id.clone(), grp.to_string()))
                    })
                    .collect();
                for (id, grp) in members {
                    if let Some(mut sc) = st.get(&id).cloned() {
                        sc.group = cascade_delete_group(&g, &grp);
                        let _ = st.update(sc);
                    }
                }
            }
            collapsed
                .borrow_mut()
                .retain(|p| !rdb_connstore::is_descendant(p, &g));
            let groups: Vec<String> = collapsed.borrow().iter().cloned().collect();
            let _ = settings
                .borrow_mut()
                .update(|s| s.ui_state.collapsed_groups = groups);
            w.set_connections(build_sidebar_model(
                &store.borrow(),
                &collapsed.borrow(),
                &conn_filter.borrow(),
                &connected_ids.lock().unwrap(),
            ));
        });
    }

    // ----- rename a group: every member connection and descendant subfolder
    // follows, prefix-replaced -----
    {
        let weak = window.as_weak();
        let store = store.clone();
        let collapsed = collapsed.clone();
        let conn_filter = conn_filter.clone();
        let settings = settings.clone();
        let connected_ids = connected_ids.clone();
        window.on_group_rename(move |old, new| {
            let Some(w) = weak.upgrade() else {
                return;
            };
            let old = old.to_string();
            let Some(new) = rdb_connstore::normalize_group_path(&new) else {
                return;
            };
            // Also rejects a no-op rename (new == old counts as its own
            // descendant) and renaming a folder into its own subtree, which
            // would otherwise create a cycle.
            if rdb_connstore::is_descendant(&new, &old) {
                return;
            }
            {
                let mut st = store.borrow_mut();
                let members: Vec<(String, String)> = st
                    .list()
                    .iter()
                    .filter_map(|s| {
                        let grp = s.group.as_deref()?;
                        rdb_connstore::is_descendant(grp, &old)
                            .then(|| (s.id.clone(), grp.to_string()))
                    })
                    .collect();
                for (id, grp) in members {
                    if let Some(mut sc) = st.get(&id).cloned() {
                        sc.group = Some(cascade_rename_group(&old, &new, &grp));
                        let _ = st.update(sc);
                    }
                }
            }
            // Carry the collapsed state over so renaming doesn't silently
            // re-expand a group (or one of its subfolders) the user had
            // folded shut.
            {
                let mut c = collapsed.borrow_mut();
                let renamed: Vec<String> = c
                    .iter()
                    .filter(|p| rdb_connstore::is_descendant(p, &old))
                    .cloned()
                    .collect();
                for p in renamed {
                    c.remove(&p);
                    c.insert(cascade_rename_group(&old, &new, &p));
                }
            }
            let groups: Vec<String> = collapsed.borrow().iter().cloned().collect();
            let _ = settings
                .borrow_mut()
                .update(|s| s.ui_state.collapsed_groups = groups);
            w.set_connections(build_sidebar_model(
                &store.borrow(),
                &collapsed.borrow(),
                &conn_filter.borrow(),
                &connected_ids.lock().unwrap(),
            ));
        });
    }

    // ----- connection-picker search (filter the connection list) -----
    {
        let weak = window.as_weak();
        let store = store.clone();
        let collapsed = collapsed.clone();
        let conn_filter = conn_filter.clone();
        let connected_ids = connected_ids.clone();
        window.on_conn_filter(move |t| {
            let Some(w) = weak.upgrade() else {
                return;
            };
            *conn_filter.borrow_mut() = t.to_string();
            w.set_connections(build_sidebar_model(
                &store.borrow(),
                &collapsed.borrow(),
                &conn_filter.borrow(),
                &connected_ids.lock().unwrap(),
            ));
        });
    }

    // ----- star/unstar a saved connection -----
    {
        let weak = window.as_weak();
        let store = store.clone();
        let collapsed = collapsed.clone();
        let conn_filter = conn_filter.clone();
        let connected_ids = connected_ids.clone();
        window.on_toggle_favorite(move |idx| {
            let Some(w) = weak.upgrade() else {
                return;
            };
            let id = {
                let s = store.borrow();
                match s.list().get(idx as usize) {
                    Some(c) => (c.id.clone(), c.favorite),
                    None => return,
                }
            };
            let (id, was_fav) = id;
            let _ = store.borrow_mut().set_favorite(&id, !was_fav);
            w.set_connections(build_sidebar_model(
                &store.borrow(),
                &collapsed.borrow(),
                &conn_filter.borrow(),
                &connected_ids.lock().unwrap(),
            ));
        });
    }
    // ----- connection context menu actions (0 = Duplicate, 1 = Copy as URL, 2 = Delete) -----
    {
        let weak = window.as_weak();
        let store = store.clone();
        let collapsed = collapsed.clone();
        let conn_filter = conn_filter.clone();
        let connected_ids = connected_ids.clone();
        let fill_detail = fill_detail.clone();
        window.on_conn_context_action(move |idx, action| {
            let Some(w) = weak.upgrade() else {
                return;
            };
            match action {
                0 => {
                    // Duplicate connection
                    let dup_result = {
                        let mut st = store.borrow_mut();
                        let Some(src) = st.list().get(idx as usize).cloned() else {
                            return;
                        };
                        let pw = st.get_password(&src.id).ok().flatten().unwrap_or_default();
                        let ssh_sec = st.get_ssh_secret(&src.id).ok().flatten();
                        let mut dup = rdb_connstore::SavedConnection::new(
                            format!("{} Copy", src.name),
                            src.engine,
                            src.host.clone(),
                            src.port,
                            src.user.clone(),
                        );
                        dup.database = src.database;
                        dup.sslmode = src.sslmode;
                        dup.color = src.color;
                        dup.env_tag = src.env_tag;
                        dup.group = src.group;
                        dup.params = src.params;
                        dup.local = src.local;
                        dup.tags = src.tags;
                        dup.ssh_enabled = src.ssh_enabled;
                        dup.ssh_host = src.ssh_host;
                        dup.ssh_port = src.ssh_port;
                        dup.ssh_user = src.ssh_user;
                        dup.ssh_auth_mode = src.ssh_auth_mode;
                        dup.ssh_key_path = src.ssh_key_path;
                        let new_id = dup.id.clone();
                        st.save_connection_with_ssh(dup, Some(&pw), ssh_sec.as_deref())
                            .ok()
                            .and_then(|()| st.list().iter().position(|c| c.id == new_id))
                    };
                    if let Some(new_idx) = dup_result {
                        if let Ok(cids) = connected_ids.lock() {
                            w.set_connections(build_sidebar_model(
                                &store.borrow(),
                                &collapsed.borrow(),
                                &conn_filter.borrow(),
                                &cids,
                            ));
                        }
                        fill_detail(new_idx as i32);
                    }
                }
                1 => {
                    // Copy as URL
                    let url = {
                        let st = store.borrow();
                        let Some(sc) = st.list().get(idx as usize) else {
                            return;
                        };
                        let pw = st.get_password(&sc.id).ok().flatten();
                        export::conn_to_url(sc, pw.as_deref())
                    };
                    let _ = clip_set(&url);
                }
                2 => {
                    // Delete connection
                    let removed = {
                        let mut st = store.borrow_mut();
                        let Some(id) = st.list().get(idx as usize).map(|c| c.id.clone()) else {
                            return;
                        };
                        let _ = st.delete_password(&id);
                        st.remove(&id).is_ok()
                    };
                    if removed {
                        w.set_selected_conn(-1);
                        if let Ok(cids) = connected_ids.lock() {
                            w.set_connections(build_sidebar_model(
                                &store.borrow(),
                                &collapsed.borrow(),
                                &conn_filter.borrow(),
                                &cids,
                            ));
                        }
                    }
                }
                _ => {}
            }
        });
    }

    // ----- drag-reorder within a group, or drop onto a different group -----
    {
        let weak = window.as_weak();
        let store = store.clone();
        let collapsed = collapsed.clone();
        let conn_filter = conn_filter.clone();
        let connected_ids = connected_ids.clone();
        window.on_reorder_conn(move |from_idx, delta, drop_y| {
            let Some(w) = weak.upgrade() else {
                return;
            };
            let group_key = |c: &rdb_connstore::SavedConnection| {
                c.group
                    .as_deref()
                    .filter(|g| !g.trim().is_empty())
                    .unwrap_or(UNGROUPED)
                    .to_string()
            };

            // Cross-group drop: the release point landed on a different
            // group's header or row than the dragged connection's own group.
            let rendered = build_conn_items(
                &store.borrow(),
                &collapsed.borrow(),
                &conn_filter.borrow(),
                &connected_ids.lock().unwrap(),
            );
            if let Some(target_group) = row_group_at_y(&rendered, drop_y) {
                let from_id = {
                    let s = store.borrow();
                    let Some(from) = s.list().get(from_idx as usize) else {
                        return;
                    };
                    if group_key(from) == target_group {
                        None
                    } else {
                        Some(from.id.clone())
                    }
                };
                if let Some(id) = from_id {
                    let sc = store.borrow().get(&id).cloned();
                    if let Some(mut sc) = sc {
                        sc.group = if target_group == UNGROUPED {
                            None
                        } else {
                            Some(target_group)
                        };
                        let _ = store.borrow_mut().update(sc);
                    }
                    w.set_connections(build_sidebar_model(
                        &store.borrow(),
                        &collapsed.borrow(),
                        &conn_filter.borrow(),
                        &connected_ids.lock().unwrap(),
                    ));
                    return;
                }
            }

            // Same-group reorder: resolve the row-step delta against the
            // dragged connection's own group, using the same (favorite desc,
            // order asc) display order as the builder.
            if delta == 0 {
                return;
            }
            let (from_id, target_vec_idx) = {
                let s = store.borrow();
                let list = s.list();
                let Some(from) = list.get(from_idx as usize) else {
                    return;
                };
                let g = group_key(from);
                let mut members: Vec<usize> = list
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| group_key(c) == g)
                    .map(|(i, _)| i)
                    .collect();
                members.sort_by_key(|&i| (!list[i].favorite, list[i].order));
                let Some(pos) = members.iter().position(|&i| i == from_idx as usize) else {
                    return;
                };
                let target_pos =
                    (pos as i64 + delta as i64).clamp(0, members.len() as i64 - 1) as usize;
                if target_pos == pos {
                    return;
                }
                (from.id.clone(), members[target_pos])
            };
            let _ = store.borrow_mut().reorder(&from_id, target_vec_idx);
            w.set_connections(build_sidebar_model(
                &store.borrow(),
                &collapsed.borrow(),
                &conn_filter.borrow(),
                &connected_ids.lock().unwrap(),
            ));
        });
    }

    // ----- disconnect: drop the driver and return to the picker -----
    {
        let weak = window.as_weak();
        let current = current.clone();
        let rt = rt.clone();
        let cur_engine = cur_engine.clone();
        let expanded_tables = expanded_tables.clone();
        let loaded_dbs = loaded_dbs.clone();
        let collapsed_categories = collapsed_categories.clone();
        let raw_nodes = raw_nodes.clone();
        let workspace_tabs = workspace_tabs.clone();
        let active_tab_id = active_tab_id.clone();
        let active_group1_tab_id = active_group1_tab_id.clone();
        let current_connection_id = current_connection_id.clone();
        let tab_runs = tab_runs.clone();
        let driver_pool = driver_pool.clone();
        let store = store.clone();
        let collapsed = collapsed.clone();
        let conn_filter = conn_filter.clone();
        let connected_ids = connected_ids.clone();
        let activate_connection = crate::wire::connect::build_activate_connection(state);
        let restore_tab = restore_tab.clone();
        let save_active_tab = save_active_tab.clone();
        let state = state.clone();
        window.on_disconnect(move || {
            let Some(w) = weak.upgrade() else {
                return;
            };
            // Which connection this actually drops — the one currently
            // browsed. Two connections can be live at once; this must never
            // be confused with "disconnect everything".
            let disconnecting_id = current_connection_id.lock().unwrap().clone();
            if let Some(id) = &disconnecting_id {
                connected_ids.lock().unwrap().remove(id);
            }
            // Cancel the in-flight query before tearing the connection down,
            // so the server drops it instead of running it to completion.
            // Resolved by `disconnecting_id`, not the legacy `current` slot —
            // with two connections open they can point at different ones.
            {
                let current = current.clone();
                let driver_pool = driver_pool.clone();
                let disconnecting_id = disconnecting_id.clone();
                rt.spawn(async move {
                    let driver =
                        resolve_driver(&driver_pool, &current, disconnecting_id.as_deref())
                            .await
                            .map(|(_, d)| d);
                    let Some(driver) = driver else { return };
                    let _ = driver.cancel_running().await;
                    // Drop the pool entry too, not just `current` — but only
                    // if a fast reconnect hasn't already replaced it.
                    if let Some(id) = disconnecting_id {
                        let mut pool = driver_pool.write().await;
                        if still_the_disconnected_driver(&pool, &id, &driver) {
                            pool.remove(&id);
                        }
                    }
                });
            }
            // Only runs on this connection stop. A query another tab started
            // on a connection that stays open carries on.
            let stopped: HashSet<String> = {
                let mut runs = tab_runs.borrow_mut();
                runs.iter_mut()
                    .filter(|(_, run)| run.connection_id == disconnecting_id)
                    .map(|(id, run)| {
                        run.stop();
                        id.clone()
                    })
                    .collect()
            };
            for (p, active) in [(0usize, &active_tab_id), (1, &active_group1_tab_id)] {
                let on_screen = active.lock().unwrap().clone();
                if on_screen.is_some_and(|id| stopped.contains(&id)) {
                    set_p_query_running(&w, p, false);
                    set_p_streaming(&w, p, false);
                }
            }
            // The Assistant holds its own driver handle and would keep querying.
            if let Some(id) = &disconnecting_id {
                w.invoke_agent_connection_closed(id.into());
            }
            w.set_selected_conn(-1);
            w.set_active_table(SharedString::default());
            w.set_status_conn(SharedString::from("no connection"));
            w.set_status_latency(SharedString::default());
            w.set_schema_tree(ModelRc::from(Rc::new(VecModel::<TreeNode>::default())));
            w.set_structure_columns(ModelRc::from(Rc::new(VecModel::<StructField>::default())));
            // Keep every tab. Table and collection tabs are connection-scoped,
            // but each records the `connection_id` it was opened against, so
            // reconnecting to the same connection can pick them straight back
            // up. Dropping them here is what made a collection tab vanish when
            // the user switched connections — a switch is a disconnect followed
            // by a connect, so this path ran and took the tab with it. The rows
            // already fetched stay readable while disconnected; only the
            // spinner is cleared, since nothing is loading any more.
            {
                let mut tabs = workspace_tabs.lock().unwrap();
                for t in tabs.iter_mut().filter(|t| stopped.contains(&t.id)) {
                    t.loading = false;
                }
                let keep_active = active_tab_id
                    .lock()
                    .unwrap()
                    .clone()
                    .filter(|id| tabs.iter().any(|t| t.id == *id))
                    .or_else(|| tabs.first().map(|t| t.id.clone()));
                *active_tab_id.lock().unwrap() = keep_active.clone();
                set_workspace_tabs(&w, &tabs, keep_active.as_deref());
            }
            *current_connection_id.lock().unwrap() = None;
            clear_grid(&w, 0);
            *cur_engine.borrow_mut() = None;
            expanded_tables.lock().unwrap().clear();
            loaded_dbs.lock().unwrap().clear();
            *collapsed_categories.borrow_mut() = default_collapsed_cats();
            raw_nodes.lock().unwrap().clear();
            // Only fall back to the landing picker when no other connection
            // is actually still connected — with two connections open,
            // disconnecting one must not blow away the other's workspace.
            // `connected_ids` (not tab scoping — a tab keeps its
            // `connection_id` after its connection drops) already had
            // `disconnecting_id` removed above, so any entry left here is a
            // genuinely different, still-live connection.
            let other_live = !connected_ids.lock().unwrap().is_empty();
            // The connection the workspace carries on with: whatever the
            // focused tab belongs to, as long as that one is itself still
            // live. A tab of a connection disconnected earlier leaves
            // nothing to carry on with, live sibling or not.
            let surviving = focused_tab_connection_id(&active_tab_id, &workspace_tabs)
                .filter(|cid| connected_ids.lock().unwrap().contains(cid));
            // Reactivating below refills the slot from the pool. With
            // nothing to reactivate it has to be emptied here instead, or it
            // keeps handing out the driver that was just dropped.
            if surviving.is_none() {
                let current = current.clone();
                rt.spawn(async move {
                    *current.lock().await = None;
                });
            }
            w.set_connections(build_sidebar_model(
                &store.borrow(),
                &collapsed.borrow(),
                &conn_filter.borrow(),
                &connected_ids.lock().unwrap(),
            ));
            w.invoke_agent_refresh_connections();
            if other_live {
                // Resync chrome to whatever tab stayed focused, so the
                // topbar reflects a connection that's actually still there
                // instead of the one just dropped.
                sync_conn_chrome(&w, &store.borrow(), surviving.as_deref());
                if surviving.is_none() {
                    // The focused tab's own connection is the one just
                    // dropped: carry on in one that is still live rather
                    // than leaving an empty sidebar under a dead tab.
                    save_active_tab(&w);
                    move_to_live_connection(
                        &w,
                        &store,
                        &workspace_tabs,
                        &connected_ids,
                        &current_connection_id,
                        &restore_tab,
                        &activate_connection,
                    );
                }
                if let Some(cid) = surviving {
                    *current_connection_id.lock().unwrap() = Some(cid.clone());
                    // The teardown above cleared state the survivor still
                    // needs: its engine (every `cur_engine` guard — open
                    // table, browse, add column — silently no-ops without
                    // it), its sidebar tree, and the `current` slot the
                    // health poll pings. Reactivating it from the pool puts
                    // all three back without a handshake.
                    activate_connection(&w, &cid);
                }
            } else {
                w.set_connected(false);
            }
            paint_run_states(&w, &state);
        });
    }

    // ----- disconnect all: the rail's Home, back to the picker -----
    {
        let weak = window.as_weak();
        let rt = rt.clone();
        let current = current.clone();
        let driver_pool = driver_pool.clone();
        let connected_ids = connected_ids.clone();
        let connect_handle = connect_handle.clone();
        window.on_disconnect_all(move || {
            let Some(w) = weak.upgrade() else {
                return;
            };
            // Connects still in flight would land afterwards and bring a
            // connection back behind the picker.
            for (_, h) in connect_handle.borrow_mut().drain() {
                h.abort();
            }
            let ids: Vec<String> = connected_ids.lock().unwrap().drain().collect();
            for id in &ids {
                w.invoke_agent_connection_closed(id.into());
            }
            {
                let current = current.clone();
                let driver_pool = driver_pool.clone();
                rt.spawn(async move {
                    for id in ids {
                        let entry = driver_pool.write().await.remove(&id);
                        if let Some((_, driver)) = entry {
                            let _ = driver.cancel_running().await;
                        }
                    }
                    *current.lock().await = None;
                });
            }
            // With nothing left live, the single disconnect's teardown is the
            // "last connection closed" path: grid, tree and topbar cleared,
            // every tab kept, picker shown.
            w.invoke_disconnect();
        });
    }

    // ----- reconnect: retry the current connection after a health drop -----
    {
        let weak = window.as_weak();
        let store = store.clone();
        let workspace_tabs = workspace_tabs.clone();
        let active_tab_id = active_tab_id.clone();
        let active_group1_tab_id = active_group1_tab_id.clone();
        window.on_reconnect(move || {
            let Some(w) = weak.upgrade() else {
                return;
            };
            // An offline tab's Connect: open the focused tab's own connection.
            // `selected_conn` stays on the sidebar's live one (see
            // `point_context_at_tab`).
            if w.get_conn_status() == "offline" {
                let active = if w.get_active_pane() == 1 {
                    &active_group1_tab_id
                } else {
                    &active_tab_id
                };
                let idx = focused_tab_connection_id(active, &workspace_tabs)
                    .and_then(|id| store.borrow().list().iter().position(|c| c.id == id));
                if let Some(idx) = idx {
                    w.invoke_connect_clicked(idx as i32);
                }
                return;
            }
            // The health poll leaves selected_conn pointing at the live
            // connection, so replay the connect path against it.
            let idx = w.get_selected_conn();
            if idx >= 0 {
                w.invoke_connect_clicked(idx);
            }
        });
    }

    // ----- open an external link (Product Hunt / GitHub) in the browser -----
    {
        window.on_open_url(move |u| {
            let _ = open::that(u.as_str());
        });
    }
}

/// Focuses the first tab whose connection is still live, which carries the
/// whole context (sidebar, topbar, engine) over to it. With no such tab,
/// activates the first live connection in the store's order and opens a
/// fresh tab on it.
fn move_to_live_connection(
    w: &MainWindow,
    store: &Rc<RefCell<rdb_connstore::ConnStore>>,
    workspace_tabs: &Arc<Mutex<Vec<WorkspaceTab>>>,
    connected_ids: &Arc<Mutex<HashSet<String>>>,
    current_connection_id: &Arc<Mutex<Option<String>>>,
    restore_tab: &WindowPaneFn,
    activate_connection: &WindowConnFn,
) {
    let live = connected_ids.lock().unwrap().clone();
    let tab_idx = workspace_tabs
        .lock()
        .unwrap()
        .iter()
        .position(|t| t.connection_id.as_ref().is_some_and(|c| live.contains(c)));
    if let Some(idx) = tab_idx {
        restore_tab(w, idx);
        return;
    }
    let Some(cid) = store
        .borrow()
        .list()
        .iter()
        .find(|c| live.contains(&c.id))
        .map(|c| c.id.clone())
    else {
        return;
    };
    *current_connection_id.lock().unwrap() = Some(cid.clone());
    sync_conn_chrome(w, &store.borrow(), Some(&cid));
    w.set_conn_status(SharedString::from("connected"));
    activate_connection(w, &cid);
    w.invoke_new_tab();
}

/// Drives the app to a reference state for screenshots and e2e tests,
/// gated behind `RDB_SCREEN` (mock mode only). Kept out of `wire`: this is
/// test harness plumbing, not a real callback.
type ScreenCond = Rc<dyn Fn(&MainWindow) -> bool>;
type ScreenAct = Rc<dyn Fn(&MainWindow)>;

/// RDB_SCREEN drives the app to a reference state for screenshots and the
/// e2e harness: "workspace" connects + opens emiten; "sql" opens + runs the
/// saved query; the rest open a specific modal/view. Each `schedule_*`
/// helper below owns one screen family and no-ops for any other screen, so
/// this function is just the list of families, not their branching.
fn wire_screen_harness(
    window: &MainWindow,
    store: &Rc<RefCell<rdb_connstore::ConnStore>>,
    load_editor_text: &PaneTextFn,
) {
    let Ok(screen) = std::env::var("RDB_SCREEN") else {
        return;
    };
    let seed_agent = matches!(
        screen.as_str(),
        "agent"
            | "agent-markdown"
            | "agent-markdown-wide"
            | "agent-selection"
            | "agent-send-unconfigured"
            | "agent-send"
            | "agent-settings"
            | "agent-settings-behavior"
            | "agent-narrow"
            | "agent-database"
            | "agent-model"
            | "agent-template"
            | "agent-settings-templates"
            | "agent-approval"
            | "agent-busy"
    ) && !store
        .borrow()
        .list()
        .iter()
        .any(|item| item.name == "screen agent");
    if seed_agent {
        let mut connection = rdb_connstore::SavedConnection::new(
            "screen agent",
            rdb_connstore::Engine::Postgres,
            "203.0.113.10",
            5432,
            "screen_user",
        );
        connection.database = Some("sample_db".into());
        if store.borrow_mut().add(connection).is_err() {
            screen_fail("could not seed agent connection");
        }
    }
    pin_theme(window);
    if screen == "query-tab-switch" && mock::mock_mode() {
        schedule_query_tab_switch(window, load_editor_text);
        return;
    }
    if screen == "theme-cycle" {
        schedule_theme_cycle(window);
        return;
    }
    schedule_connect_timer(window, store, &screen);
    schedule_multi_connection_scenario(window, store, &screen);
    schedule_sql_open_timer(window, &screen);
    schedule_modal_timer(window, &screen);
    schedule_workspace_open_timer(window, &screen);
    schedule_grid_edit_scenarios(window, &screen);
    schedule_tab_flow_scenarios(window, &screen);
    schedule_sql_editor_scenarios(window, &screen, load_editor_text);
    if matches!(
        screen.as_str(),
        "agent"
            | "agent-markdown"
            | "agent-markdown-wide"
            | "agent-selection"
            | "agent-send-unconfigured"
            | "agent-send"
            | "agent-settings"
            | "agent-settings-behavior"
            | "agent-narrow"
            | "agent-database"
            | "agent-model"
            | "agent-template"
            | "agent-settings-templates"
            | "agent-approval"
            | "agent-busy"
    ) {
        let show_settings = matches!(
            screen.as_str(),
            "agent-settings" | "agent-settings-behavior" | "agent-settings-templates"
        );
        let show_behavior = screen == "agent-settings-behavior";
        let show_templates = screen == "agent-settings-templates";
        let seed_template = screen == "agent-template" || show_templates;
        let switch_database = screen == "agent-database";
        let select_model = screen == "agent-model";
        let send_selection = screen == "agent-selection";
        let send_unconfigured = screen == "agent-send-unconfigured";
        let send_chat = screen == "agent-send";
        let load_selection = load_editor_text.clone();
        sequence(
            window,
            vec![(
                "agent connected",
                Rc::new(|w| w.get_connected()),
                Rc::new(move |w| {
                    if send_unconfigured {
                        w.set_agent_open(true);
                        w.set_agent_draft("Count users".into());
                        w.invoke_agent_send("Count users".into());
                        if w.get_agent_conversations().row_count() != 0
                            || w.get_agent_draft() != "Count users"
                            || !w.get_agent_status().contains("Configure a model")
                        {
                            screen_fail("failed send created a conversation or cleared the draft");
                        }
                    } else if send_chat {
                        w.set_agent_open(true);
                        w.invoke_agent_save_config(
                            "Local".into(),
                            "Ollama".into(),
                            "http://127.0.0.1:1/v1".into(),
                            "mock".into(),
                            "".into(),
                        );
                        w.set_agent_mode(1);
                        w.set_agent_draft("Count users".into());
                        w.invoke_agent_send("Count users".into());
                        if w.get_agent_selected_conversation() < 0
                            || w.get_agent_mode() != 1
                            || w.get_agent_draft() != ""
                            || w.get_agent_messages().row_count() != 1
                        {
                            screen_fail("accepted send did not keep Agent mode and chat state");
                        }
                    } else if send_selection {
                        w.invoke_new_tab();
                        load_selection(0, "SELECT 1");
                        w.invoke_editor_press(0, 0, false);
                        w.invoke_editor_drag(0, 0, 6);
                        w.invoke_agent_send_selection(0);
                        if !w
                            .get_agent_selection_preview()
                            .starts_with("Selection: SELECT")
                        {
                            screen_fail("editor selection did not reach the agent composer");
                        }
                    } else {
                        w.set_agent_open(true);
                        w.invoke_agent_new_conversation();
                        if screen == "agent-markdown" || screen == "agent-markdown-wide" {
                            if screen == "agent-markdown-wide" {
                                w.set_agent_panel_width(560.0);
                            }
                            let blocks = vec![
                                AgentBlock { kind: 1, formatted: slint::StyledText::from_markdown("Sample query").unwrap(), plain: "Sample query".into(), prefix: "".into() },
                                AgentBlock { kind: 0, formatted: slint::StyledText::from_markdown("Use **orders** to inspect recent records. Review the schema before running a query across several related tables.").unwrap(), plain: "Use orders to inspect recent records. Review the schema before running a query across several related tables.".into(), prefix: "".into() },
                                AgentBlock { kind: 2, formatted: slint::StyledText::from_markdown("Filter by date before running the query.").unwrap(), plain: "Filter by date before running the query.".into(), prefix: "•".into() },
                                AgentBlock { kind: 3, formatted: slint::StyledText::from_plain_text(""), plain: "-- Recent orders from the active database\nSELECT orders.id, orders.created_at, orders.customer_id, orders.total_amount\nFROM orders\nWHERE orders.created_at >= CURRENT_DATE - INTERVAL '30 days'\n  AND orders.status IN ('paid', 'shipped', 'delivered')\nORDER BY orders.created_at DESC;".into(), prefix: "sql".into() },
                                AgentBlock { kind: 4, formatted: slint::StyledText::from_markdown("Table: orders\n\nPurpose: Recent sample records with a longer description that wraps inside the panel.").unwrap(), plain: "Table: orders\n\nPurpose: Recent sample records with a longer description that wraps inside the panel.".into(), prefix: "1.".into() },
                                AgentBlock { kind: 0, formatted: slint::StyledText::from_markdown("**Note:** Check the column types and the number of matching rows before using the query. This final paragraph must stay inside the same message card even when the SQL wraps across several lines.").unwrap(), plain: "Note: Check the column types and the number of matching rows before using the query. This final paragraph must stay inside the same message card even when the SQL wraps across several lines.".into(), prefix: "".into() },
                            ];
                            w.set_agent_messages(ModelRc::from(Rc::new(VecModel::from(vec![
                                AgentMessage {
                                    role: "assistant".into(),
                                    blocks: ModelRc::from(Rc::new(VecModel::from(blocks))),
                                    steps: "describe_schema\nexecute_query · 12 rows".into(),
                                },
                            ]))));
                        }
                        if screen == "agent-busy" {
                            // A run mid-way: the busy line, its progress text
                            // and Stop in place of Send.
                            w.set_agent_messages(ModelRc::from(Rc::new(VecModel::from(vec![
                                AgentMessage {
                                    role: "user".into(),
                                    blocks: ModelRc::from(Rc::new(VecModel::from(vec![
                                        AgentBlock {
                                            kind: 0,
                                            formatted: slint::StyledText::from_plain_text(
                                                "Count orders by status",
                                            ),
                                            plain: "Count orders by status".into(),
                                            prefix: "".into(),
                                        },
                                    ]))),
                                    steps: "".into(),
                                },
                            ]))));
                            w.set_agent_busy(true);
                            w.set_agent_status("Turn 2/30 · Running a query".into());
                        }
                        if screen == "agent-approval" {
                            // A destructive proposal long enough that the SQL box
                            // has to scroll: the buttons must stay on screen.
                            let sql = (1..=12)
                                .map(|n| format!("DELETE FROM sample_orders_{n};"))
                                .collect::<Vec<_>>()
                                .join("\n");
                            w.set_agent_proposed_write(sql.into());
                            w.set_agent_write_target("screen agent / sample_db".into());
                            w.set_agent_write_destructive(true);
                        }
                    }
                    if seed_template {
                        w.invoke_agent_new_template();
                        w.invoke_agent_add_template_engine("PostgreSQL".into());
                        w.invoke_agent_save_template(
                            "SQL style".into(),
                            "Use explicit JOIN syntax.".into(),
                        );
                        w.invoke_agent_new_conversation();
                        if !w
                            .get_agent_selected_templates()
                            .iter()
                            .any(|name| name == "SQL style")
                        {
                            screen_fail("default prompt template was not selected");
                        }
                    }
                    if select_model {
                        w.invoke_agent_save_config(
                            "Local model".into(),
                            "Ollama".into(),
                            "http://localhost:11434/v1".into(),
                            "example".into(),
                            "".into(),
                        );
                        if w.get_agent_config_choice() != "Local model" {
                            screen_fail("agent model selector did not load the saved config");
                        }
                        w.invoke_agent_choose_config("Local model".into());
                        w.invoke_agent_save_config(
                            "Local model".into(),
                            "Ollama".into(),
                            "http://localhost:11434/v1".into(),
                            "example-edited".into(),
                            "".into(),
                        );
                        if w.get_agent_config_model() != "example-edited"
                            || w.get_agent_config_options().row_count() != 1
                            || !w.get_agent_config_editing()
                        {
                            screen_fail("saved model could not be edited");
                        }
                    }
                    if switch_database {
                        w.set_db_list(ModelRc::from(Rc::new(VecModel::from(vec![
                            SharedString::from("sample_db"),
                            SharedString::from("sample_analytics"),
                        ]))));
                        w.invoke_agent_select_database("sample_analytics".into());
                        if w.get_agent_database_name() != "sample_analytics" {
                            screen_fail("agent database switch did not bind a new conversation");
                        }
                    }
                    if show_settings {
                        w.set_settings_tab(3);
                        w.set_agent_settings_section(if show_templates {
                            2
                        } else if show_behavior {
                            1
                        } else {
                            0
                        });
                        w.set_settings_open(true);
                    }
                    if !send_selection && !w.get_agent_open() {
                        screen_fail("agent panel did not open");
                    }
                    if send_chat && w.get_agent_selected_conversation() < 0 {
                        screen_fail("sent message did not open a conversation");
                    }
                    if !send_chat && !send_selection && w.get_agent_selected_conversation() >= 0 {
                        screen_fail("empty draft created a conversation");
                    }
                }),
            )],
        );
        if send_chat {
            sequence(
                window,
                vec![(
                    "agent request settled",
                    Rc::new(|w| {
                        w.get_agent_selected_conversation() >= 0
                            && w.get_agent_messages().row_count() == 1
                            && !w.get_agent_busy()
                    }),
                    Rc::new(|w| {
                        if w.get_agent_status().contains("cancelled") {
                            screen_fail("agent request was cancelled before the model responded");
                        }
                    }),
                )],
            );
        }
        if send_selection {
            sequence(
                window,
                vec![(
                    "selection panel opened",
                    Rc::new(|w| w.get_agent_open()),
                    Rc::new(|w| {
                        if w.get_agent_selected_conversation() < 0 {
                            screen_fail("sent message did not open a conversation");
                        }
                        if w.get_agent_selection_preview().is_empty() {
                            screen_fail("editor selection disappeared before panel opened");
                        }
                        w.set_agent_draft("Show @us".into());
                        w.invoke_agent_mention_query("Show @us".into());
                        if !w
                            .get_agent_mention_options()
                            .iter()
                            .any(|name| name == "users")
                        {
                            screen_fail("active database table was missing from agent mentions");
                        }
                        w.invoke_agent_mention_selected("users".into());
                        if w.get_agent_draft() != "Show @users " {
                            screen_fail("agent mention did not enter the selected table");
                        }
                    }),
                )],
            );
        }
    }
}

/// "connections" IS the pre-connect screen; connecting would swap it for
/// the workspace before the shot fires.
fn schedule_connect_timer(
    window: &MainWindow,
    store: &Rc<RefCell<rdb_connstore::ConnStore>>,
    screen: &str,
) {
    // "tooltip" hovers a control on this same pre-connect screen.
    if matches!(
        screen,
        "connections"
            | "tooltip"
            | "export-menu"
            | "menu-hover"
            | "multi-connection"
            | "multi-connection-sidebar"
            | "prod-confirm"
    ) {
        return;
    }
    let idx = store
        .borrow()
        .list()
        .iter()
        .position(|s| s.name == "chat bot")
        .map(|i| i as i32)
        .unwrap_or(0);
    connect_after(window, idx, 250);
    // "rail": open a second connection, then switch back to the first
    // through the pool, so the rail shows two live tiles.
    if screen == "rail" {
        connect_after(window, if idx == 0 { 1 } else { 0 }, 1500);
        connect_after(window, idx, 2800);
    }
}

/// Aborts the run with a readable reason. A screen that quietly fails to
/// reach its end state still paints a frame and still exits 0, so anything
/// this harness actually *checks* has to end the process itself.
fn screen_fail(msg: &str) -> ! {
    eprintln!("SCREEN ASSERT FAILED: {msg}");
    std::process::exit(2);
}

/// Runs `steps` in order: each waits for its condition, then fires its action
/// once. A step whose condition never holds inside `TICK_LIMIT` fails the run
/// rather than letting the screenshot land on a half-driven UI, which would
/// read as a pass.
fn sequence(window: &MainWindow, steps: Vec<(&'static str, ScreenCond, ScreenAct)>) {
    const TICK_LIMIT: u32 = 30; // 3s per step
    let weak = window.as_weak();
    let t: &'static slint::Timer = Box::leak(Box::new(slint::Timer::default()));
    let state = Rc::new(RefCell::new((0usize, 0u32)));
    t.start(
        slint::TimerMode::Repeated,
        std::time::Duration::from_millis(100),
        move || {
            let Some(w) = weak.upgrade() else {
                t.stop();
                return;
            };
            let (step, ticks) = *state.borrow();
            let Some((name, cond, act)) = steps.get(step) else {
                t.stop();
                return;
            };
            if cond(&w) {
                act(&w);
                *state.borrow_mut() = (step + 1, 0);
            } else if ticks + 1 > TICK_LIMIT {
                screen_fail(&format!(
                    "step '{name}' never became ready; tabs={} active={} engine={:?} tree_loading={}",
                    tab_strip(&w),
                    w.get_active_tab(),
                    active_tab_engine(&w),
                    w.get_tree_loading(),
                ));
            } else {
                *state.borrow_mut() = (step, ticks + 1);
            }
        },
    );
}

/// Exercises live selection and completion of each transition, rather than
/// pinning a single palette before the screenshot.
fn schedule_theme_cycle(window: &MainWindow) {
    let mut steps: Vec<(&'static str, ScreenCond, ScreenAct)> = vec![];
    let palettes = [
        (1, (250, 251, 253)),
        (2, (24, 29, 36)),
        (3, (25, 25, 25)),
        (4, (16, 26, 43)),
        (5, (24, 36, 30)),
        (6, (250, 246, 238)),
        (7, (255, 255, 255)),
    ];
    for (mode, (r, g, b)) in palettes {
        steps.push((
            "previous theme settled",
            Rc::new(|w| w.global::<Tokens>().get_transition_progress() >= 1.0),
            Rc::new(move |w| {
                w.set_settings_open(true);
                let tokens = w.global::<Tokens>();
                let previous = tokens.get_canvas();
                let changed = tokens.get_theme_mode() != mode;
                w.invoke_set_theme_mode(mode);
                if tokens.get_theme_mode() != mode
                    || (changed
                        && (tokens.get_transition_progress() != 0.0
                            || tokens.get_canvas() != previous))
                {
                    screen_fail("theme did not begin from the displayed palette");
                }
            }),
        ));
        steps.push((
            "theme transition completed",
            Rc::new(move |w| {
                let tokens = w.global::<Tokens>();
                tokens.get_transition_progress() >= 1.0
                    && tokens.get_canvas() == slint::Color::from_rgb_u8(r, g, b)
            }),
            Rc::new(|_| {}),
        ));
    }
    steps.push((
        "cycle returns to system",
        Rc::new(|_| true),
        Rc::new(|w| {
            w.invoke_cycle_theme();
            if w.global::<Tokens>().get_theme_mode() != 0 {
                screen_fail("theme cycle did not return to System");
            }
            eprintln!("theme-cycle verified all modes");
        }),
    ));
    sequence(window, steps);
}

/// Whether the connection at store index `idx` has an open driver right now,
/// read off the sidebar model's own `live` flag.
fn connection_is_live(w: &MainWindow, idx: i32) -> bool {
    use slint::Model as _;
    w.get_connections().iter().any(|group| {
        group
            .rows
            .iter()
            .any(|row| row.index == idx && !row.is_header && row.live)
    })
}

/// The left group's tab strip as `engine:title` pairs, for failure messages.
fn tab_strip(w: &MainWindow) -> String {
    use slint::Model as _;
    w.get_tabs()
        .iter()
        .map(|t| format!("{}:{}", t.engine, t.title))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Badge key of the tab the left group is showing, empty when there is none.
fn active_tab_engine(w: &MainWindow) -> String {
    use slint::Model as _;
    let idx = w.get_active_tab();
    if idx < 0 {
        return String::new();
    }
    w.get_tabs()
        .row_data(idx as usize)
        .map(|t| t.engine.to_string())
        .unwrap_or_default()
}

/// The multi-connection regression, driven end to end: two live connections
/// on different engines, and every "new action" — New Query, opening a table
/// from the sidebar — has to target the connection whose tab is focused.
///
/// It asserts rather than posing for a screenshot: binding a tab to the wrong
/// database looks completely normal in a frame, which is exactly how this
/// shipped. Mock mode gives two real pooled drivers (`AnyDriver::connect`
/// builds one per connect) carrying their own engines, so the switch under
/// test is the real one and no server is needed.
fn schedule_multi_connection_scenario(
    window: &MainWindow,
    store: &Rc<RefCell<rdb_connstore::ConnStore>>,
    screen: &str,
) {
    if screen == "prod-confirm" {
        schedule_prod_confirm_scenario(window, store);
        return;
    }
    if screen != "multi-connection"
        && screen != "multi-connection-sidebar"
        && screen != "agent-multi-connection"
    {
        return;
    }
    // The screen seeds its own pair rather than leaning on the mock list:
    // RDB_STORE_DIR (which every screen needs, or the run reads the
    // developer's real connections and query tabs) replaces the seeded mock
    // store with an empty file-backed one. Two rows in the isolated store
    // cost nothing and make the scenario independent of either seed.
    for (name, engine, port) in [
        ("screen postgres", rdb_connstore::Engine::Postgres, 5432u16),
        ("screen mongo", rdb_connstore::Engine::Mongo, 27017u16),
    ] {
        if store.borrow().list().iter().any(|c| c.name == name) {
            continue;
        }
        let conn =
            rdb_connstore::SavedConnection::new(name, engine, "203.0.113.10", port, "screen_user");
        if store.borrow_mut().add(conn).is_err() {
            screen_fail(&format!("could not seed the '{name}' connection"));
        }
    }
    let idx_of = |name: &str| {
        store
            .borrow()
            .list()
            .iter()
            .position(|s| s.name == name)
            .map(|i| i as i32)
    };
    let (Some(pg), Some(mongo)) = (idx_of("screen postgres"), idx_of("screen mongo")) else {
        let names: Vec<String> = store
            .borrow()
            .list()
            .iter()
            .map(|s| s.name.clone())
            .collect();
        screen_fail(&format!(
            "the seeded connection pair is missing; saw {names:?}"
        ));
    };
    if screen == "agent-multi-connection" {
        sequence(
            window,
            vec![
                (
                    "connect to first database",
                    Rc::new(|w: &MainWindow| !w.get_connecting()),
                    Rc::new(move |w: &MainWindow| w.invoke_connect_clicked(pg)),
                ),
                (
                    "connect to second database",
                    Rc::new(move |w: &MainWindow| {
                        connection_is_live(w, pg) && !w.get_tree_loading()
                    }),
                    Rc::new(move |w: &MainWindow| w.invoke_connect_clicked(mongo)),
                ),
                (
                    "both connections appear in Assistant",
                    Rc::new(move |w: &MainWindow| {
                        use slint::Model as _;
                        connection_is_live(w, pg)
                            && connection_is_live(w, mongo)
                            && w.get_agent_connection_options().row_count() == 2
                    }),
                    Rc::new(|w: &MainWindow| {
                        w.set_agent_open(true);
                        w.invoke_agent_select_connection("screen postgres".into());
                    }),
                ),
                (
                    "Assistant focuses the selected connection",
                    Rc::new(move |w: &MainWindow| {
                        w.get_selected_conn() == pg
                            && w.get_bc_conn() == "screen postgres"
                            && w.get_agent_connection_choice() == "screen postgres"
                            && active_tab_engine(w) == "postgres"
                            && !w.get_tree_loading()
                    }),
                    Rc::new(|w: &MainWindow| {
                        w.invoke_agent_select_connection("screen mongo".into());
                    }),
                ),
                (
                    "Assistant switches back without losing options",
                    Rc::new(move |w: &MainWindow| {
                        use slint::Model as _;
                        w.get_selected_conn() == mongo
                            && w.get_bc_conn() == "screen mongo"
                            && w.get_agent_connection_choice() == "screen mongo"
                            && active_tab_engine(w) == "mongo"
                            && w.get_agent_connection_options().row_count() == 2
                            && !w.get_tree_loading()
                    }),
                    Rc::new(|_: &MainWindow| {}),
                ),
            ],
        );
        return;
    }
    if screen == "multi-connection-sidebar" {
        schedule_sidebar_mode_scenario(window, pg, mongo);
        return;
    }
    sequence(
        window,
        vec![
            (
                "connect to postgres",
                Rc::new(|w: &MainWindow| !w.get_connecting()),
                Rc::new(move |w: &MainWindow| {
                    // This scenario is the tab-decides flow: focusing a tab
                    // moves the sidebar to the tab's connection.
                    w.set_tab_focus(1);
                    w.invoke_set_tab_focus(1);
                    w.invoke_connect_clicked(pg)
                }),
            ),
            (
                "open a table on postgres",
                Rc::new(|w: &MainWindow| w.get_connected() && !w.get_tree_loading()),
                Rc::new(|w: &MainWindow| w.invoke_open_table("".into(), "emiten".into())),
            ),
            (
                "connect to mongo with the postgres tab open",
                Rc::new(|w: &MainWindow| w.get_active_table() == "emiten"),
                Rc::new(move |w: &MainWindow| w.invoke_connect_clicked(mongo)),
            ),
            (
                "the connect lands on a tab of its own connection",
                Rc::new(|w: &MainWindow| w.get_connected() && !w.get_tree_loading()),
                Rc::new(|w: &MainWindow| {
                    let engine = active_tab_engine(w);
                    if engine != "mongo" {
                        screen_fail(&format!(
                            "connecting to mongo left the focus on a '{engine}' tab"
                        ));
                    }
                    // Back to the postgres tab: it is first in the strip, and
                    // scoped tab visibility is off by default, so nothing is
                    // hidden.
                    w.invoke_select_tab(0);
                }),
            ),
            (
                "the focused tab pulls the context back to postgres",
                Rc::new(|w: &MainWindow| {
                    active_tab_engine(w) == "postgres" && !w.get_tree_loading()
                }),
                Rc::new(|w: &MainWindow| w.invoke_new_tab()),
            ),
            (
                "a new tab targets the focused tab's connection",
                Rc::new(|w: &MainWindow| {
                    use slint::Model as _;
                    w.get_tabs().row_count() >= 3
                }),
                Rc::new(|w: &MainWindow| {
                    let engine = active_tab_engine(w);
                    if engine != "postgres" {
                        screen_fail(&format!(
                            "New Query off a postgres tab opened a '{engine}' tab"
                        ));
                    }
                    // Drop the connection those postgres tabs belong to,
                    // leaving mongo as the only live one.
                    w.invoke_disconnect();
                }),
            ),
            (
                "the disconnect moves to the connection still live",
                // The focused tab's connection is gone, so focus lands on the
                // mongo tab and the sidebar follows it.
                Rc::new(|w: &MainWindow| {
                    use slint::Model as _;
                    active_tab_engine(w) == "mongo"
                        && w.get_conn_status() == "connected"
                        && !w.get_tree_loading()
                        && w.get_schema_tree().row_count() > 0
                }),
                // Back to a tab whose connection is now gone.
                Rc::new(|w: &MainWindow| w.invoke_select_tab(0)),
            ),
            (
                "focusing a disconnected tab shows it offline",
                // No auto-connect: the topbar says so, and the sidebar and
                // the rail selection stay on the connection that is still
                // live.
                Rc::new(move |w: &MainWindow| {
                    use slint::Model as _;
                    active_tab_engine(w) == "postgres"
                        && w.get_conn_status() == "offline"
                        && w.get_selected_conn() == mongo
                        && w.get_schema_tree().row_count() > 0
                }),
                // The topbar's Connect button.
                Rc::new(|w: &MainWindow| w.invoke_reconnect()),
            ),
            (
                "connect brings the tab's connection back",
                // Its `live` flag, not the tree on screen: the tree left
                // behind by the other connection is not empty, so anything
                // that only counts rows passes on the broken state too.
                Rc::new(move |w: &MainWindow| {
                    connection_is_live(w, pg) && active_tab_engine(w) == "postgres"
                }),
                // Drop postgres again; focus moves to the live mongo tab.
                Rc::new(|w: &MainWindow| w.invoke_disconnect()),
            ),
            (
                "the disconnect moves to mongo again",
                Rc::new(move |w: &MainWindow| {
                    active_tab_engine(w) == "mongo"
                        && !connection_is_live(w, pg)
                        && w.get_conn_status() == "connected"
                }),
                Rc::new(|w: &MainWindow| w.invoke_select_tab(0)),
            ),
            (
                "an offline tab offers Connect & Run",
                Rc::new(|w: &MainWindow| {
                    active_tab_engine(w) == "postgres" && w.get_run_needs_connect()
                }),
                // Run it, the way a user would.
                Rc::new(|w: &MainWindow| {
                    w.invoke_editor_key("select 1".into(), false, false, false);
                    w.invoke_run_query();
                }),
            ),
            (
                "Connect & Run opens the tab's own connection, not a live one",
                // Regression: the run used to move the tab onto whatever was
                // live, possibly production, while the topbar named this one.
                Rc::new(move |w: &MainWindow| {
                    connection_is_live(w, pg)
                        && active_tab_engine(w) == "postgres"
                        && !w.get_run_needs_connect()
                }),
                // The rail's Home.
                Rc::new(|w: &MainWindow| w.invoke_disconnect_all()),
            ),
            (
                "home closes every connection and shows the picker",
                Rc::new(move |w: &MainWindow| {
                    !w.get_connected()
                        && !connection_is_live(w, pg)
                        && !connection_is_live(w, mongo)
                }),
                Rc::new(|_w: &MainWindow| {}),
            ),
        ],
    );
}

/// The default flow: the sidebar decides where a tab runs. Switching
/// connection keeps the open tab; a tab of another driver family can't run
/// and offers the way back to its own connection.
fn schedule_sidebar_mode_scenario(window: &MainWindow, pg: i32, mongo: i32) {
    sequence(
        window,
        vec![
            (
                "connect to postgres",
                Rc::new(|w: &MainWindow| !w.get_connecting()),
                Rc::new(move |w: &MainWindow| w.invoke_connect_clicked(pg)),
            ),
            (
                "postgres is up with a tab of its own",
                Rc::new(|w: &MainWindow| {
                    w.get_connected() && !w.get_tree_loading() && active_tab_engine(w) == "postgres"
                }),
                Rc::new(move |w: &MainWindow| w.invoke_connect_clicked(mongo)),
            ),
            (
                "switching connection keeps the postgres tab, blocked with a banner",
                Rc::new(move |w: &MainWindow| {
                    connection_is_live(w, mongo)
                        && !w.get_tree_loading()
                        && active_tab_engine(w) == "postgres"
                        && w.get_run_block_text() != ""
                        && w.get_selected_conn() == mongo
                }),
                // The banner's "Switch to …".
                Rc::new(|w: &MainWindow| w.invoke_run_block_act(0)),
            ),
            (
                "the banner action moves the sidebar back to postgres",
                Rc::new(move |w: &MainWindow| {
                    !w.get_tree_loading()
                        && w.get_selected_conn() == pg
                        && w.get_run_block_text() == ""
                }),
                Rc::new(|w: &MainWindow| w.invoke_disconnect_all()),
            ),
            (
                "home closes every connection and shows the picker",
                Rc::new(move |w: &MainWindow| {
                    !w.get_connected()
                        && !connection_is_live(w, pg)
                        && !connection_is_live(w, mongo)
                }),
                Rc::new(|_w: &MainWindow| {}),
            ),
        ],
    );
}

/// A tab from a staging connection run on a PRODUCTION one asks first, once.
fn schedule_prod_confirm_scenario(
    window: &MainWindow,
    store: &Rc<RefCell<rdb_connstore::ConnStore>>,
) {
    for (name, env) in [
        ("screen staging", rdb_connstore::EnvTag::Staging),
        ("screen prod", rdb_connstore::EnvTag::Production),
    ] {
        if store.borrow().list().iter().any(|c| c.name == name) {
            continue;
        }
        let mut conn = rdb_connstore::SavedConnection::new(
            name,
            rdb_connstore::Engine::Postgres,
            "203.0.113.10",
            5432,
            "screen_user",
        );
        conn.env_tag = env;
        if store.borrow_mut().add(conn).is_err() {
            screen_fail(&format!("could not seed the '{name}' connection"));
        }
    }
    let idx_of = |name: &str| {
        store
            .borrow()
            .list()
            .iter()
            .position(|s| s.name == name)
            .map(|i| i as i32)
    };
    let (Some(stg), Some(prod)) = (idx_of("screen staging"), idx_of("screen prod")) else {
        screen_fail("the seeded staging/prod pair is missing");
    };
    let tab_conn = |w: &MainWindow| -> String {
        use slint::Model as _;
        let i = w.get_active_tab();
        w.get_tabs()
            .row_data(i.max(0) as usize)
            .map(|t| t.connection_name.to_string())
            .unwrap_or_default()
    };
    sequence(
        window,
        vec![
            (
                "connect to staging",
                Rc::new(|w: &MainWindow| !w.get_connecting()),
                Rc::new(move |w: &MainWindow| w.invoke_connect_clicked(stg)),
            ),
            (
                "staging is up with its own tab",
                Rc::new(move |w: &MainWindow| {
                    w.get_connected() && !w.get_tree_loading() && tab_conn(w) == "screen staging"
                }),
                // Sidebar decides (the default): the staging tab stays open.
                Rc::new(move |w: &MainWindow| w.invoke_connect_clicked(prod)),
            ),
            (
                "prod is up and the staging tab is still open",
                Rc::new(move |w: &MainWindow| {
                    connection_is_live(w, prod)
                        && !w.get_tree_loading()
                        && tab_conn(w) == "screen staging"
                }),
                Rc::new(|w: &MainWindow| {
                    w.invoke_editor_key("select 1".into(), false, false, false);
                    w.invoke_run_query();
                }),
            ),
            (
                "the first run on production asks first",
                Rc::new(|w: &MainWindow| w.get_prod_confirm_open()),
                Rc::new(move |w: &MainWindow| {
                    // Nothing ran while it waits.
                    if tab_conn(w) != "screen staging" {
                        screen_fail("the tab moved to prod before the confirmation");
                    }
                    w.set_prod_confirm_open(false);
                    w.invoke_prod_confirm_accept();
                }),
            ),
            (
                "confirming runs it there and the tab takes prod",
                Rc::new(move |w: &MainWindow| {
                    !w.get_query_running() && tab_conn(w) == "screen prod"
                }),
                Rc::new(|w: &MainWindow| w.invoke_run_query()),
            ),
            (
                "a second run does not ask again",
                Rc::new(|w: &MainWindow| !w.get_query_running()),
                Rc::new(|w: &MainWindow| {
                    if w.get_prod_confirm_open() {
                        screen_fail("the confirmation came back on the second run");
                    }
                    w.invoke_disconnect_all();
                }),
            ),
            (
                "home closes every connection",
                Rc::new(move |w: &MainWindow| {
                    !w.get_connected()
                        && !connection_is_live(w, stg)
                        && !connection_is_live(w, prod)
                }),
                Rc::new(|_w: &MainWindow| {}),
            ),
        ],
    );
}

fn connect_after(window: &MainWindow, idx: i32, ms: u64) {
    let weak = window.as_weak();
    let t = Box::leak(Box::new(slint::Timer::default()));
    t.start(
        slint::TimerMode::SingleShot,
        std::time::Duration::from_millis(ms),
        move || {
            if let Some(w) = weak.upgrade() {
                w.invoke_connect_clicked(idx);
            }
        },
    );
}

fn schedule_sql_open_timer(window: &MainWindow, screen: &str) {
    if !screen.starts_with("sql") {
        return;
    }
    let weak = window.as_weak();
    let t2 = Box::leak(Box::new(slint::Timer::default()));
    t2.start(
        slint::TimerMode::SingleShot,
        std::time::Duration::from_millis(1800),
        move || {
            if let Some(w) = weak.upgrade() {
                w.set_sidebar_mode(1);
                w.invoke_open_query("emiten-per-sektor".into(), 0);
            }
        },
    );
    let weak = window.as_weak();
    let t3 = Box::leak(Box::new(slint::Timer::default()));
    t3.start(
        slint::TimerMode::SingleShot,
        std::time::Duration::from_millis(2300),
        move || {
            if let Some(w) = weak.upgrade() {
                w.invoke_run_query();
            }
        },
    );
}

/// `RDB_THEME`: pin the theme for a reference shot, whatever the OS is set to.
/// Deferred past startup, which applies the persisted mode and would otherwise
/// overwrite this (the settings callback is also installed after this module).
fn pin_theme(window: &MainWindow) {
    let Ok(theme) = std::env::var("RDB_THEME") else {
        return;
    };
    let mode = serde_json::from_value(theme.into()).unwrap_or(rdb_connstore::ThemeMode::Dark);
    let weak = window.as_weak();
    slint::Timer::single_shot(std::time::Duration::ZERO, move || {
        if let Some(w) = weak.upgrade() {
            w.invoke_set_theme_mode(mode.to_index());
        }
    });
}

/// Settings tab a `settings*` screen opens on: Appearance, Updates, About.
fn settings_screen_tab(which: &str) -> i32 {
    match which {
        "settings" => 0,
        "settings-updates" => 1,
        "settings-mcp" => 4,
        _ => 2,
    }
}

/// Chrome review screens: the picker's Export menu (opened, or opened and
/// hovered), the rail notch in the light theme (in dark the card is nearly
/// the canvas colour), and the collapsed sidebar with the rail kept.
fn show_chrome_screen(w: &MainWindow, which: &str) {
    use slint::platform::{PointerEventButton, WindowEvent};
    match which {
        "notch-light" => w.invoke_set_theme_mode(1),
        "sidebar-collapsed" => w.set_sidebar_rail(true),
        // The rail's "+": the modal lists only connections not open yet.
        "conn-add" => {
            w.set_conn_modal_adding(true);
            w.invoke_open_conn_modal();
        }
        // Right-click a document tab: its rename/split/close menu.
        "tab-menu" => {
            let position = slint::LogicalPosition::new(590.0, 75.0);
            w.window().dispatch_event(WindowEvent::PointerPressed {
                position,
                button: PointerEventButton::Right,
            });
            w.window().dispatch_event(WindowEvent::PointerReleased {
                position,
                button: PointerEventButton::Right,
            });
        }
        _ => {
            // The picker footer's "Export ▾".
            let position = slint::LogicalPosition::new(466.0, 722.0);
            w.window().dispatch_event(WindowEvent::PointerPressed {
                position,
                button: PointerEventButton::Left,
            });
            w.window().dispatch_event(WindowEvent::PointerReleased {
                position,
                button: PointerEventButton::Left,
            });
            if which == "menu-hover" {
                // A row of the menu, which opens upward from the button.
                w.window().dispatch_event(WindowEvent::PointerMoved {
                    position: slint::LogicalPosition::new(466.0, 680.0),
                });
            }
        }
    }
}

/// Update screens: neither the download, the swap nor the version check runs
/// in mock mode, so fake the state each one reports.
/// Synthetic left click at a logical window position, for the screens that
/// have to go through real event delivery rather than setting properties.
fn click_at(w: &MainWindow, x: f32, y: f32) {
    use slint::platform::{PointerEventButton, WindowEvent};
    let position = slint::LogicalPosition::new(x, y);
    w.window()
        .dispatch_event(WindowEvent::PointerMoved { position });
    w.window().dispatch_event(WindowEvent::PointerPressed {
        position,
        button: PointerEventButton::Left,
    });
    w.window().dispatch_event(WindowEvent::PointerReleased {
        position,
        button: PointerEventButton::Left,
    });
}

fn show_update_screen(w: &MainWindow, which: &str) {
    if which == "whats-new" {
        // A release-please shaped sample body.
        let body = "## [9.9.9](https://example.com) (2026-01-01)\n\
            ### App Features\n\
            * **app:** show open connections as a rail ([abc1234](https://example.com))\n\
            * **app:** ask before installing a downloaded update\n\
            ### Bug Fixes\n\
            * **app:** stop tab titles truncating in the document tab strip\n";
        super::update::open_whats_new(w, "9.9.9", crate::release_notes::parse(body));
        return;
    }
    w.set_update_version("9.9.9".into());
    w.set_update_self_update_supported(true);
    w.set_update_available(true);
    if which == "update-ready" || which == "update-install" {
        // Download finished: the install-now dialog.
        w.set_update_stage("ready".into());
        w.set_update_ready_open(which != "update-install");
        if which == "update-install" {
            w.set_settings_tab(1);
            w.set_settings_open(true);
        }
        // "update-install" carries on and clicks "Install and Relaunch" for
        // real. Setting the properties by hand is not the same test: the
        // click closes the dialog from inside the button's own TouchArea,
        // which is what used to abort the app, so the event has to come
        // through the window. Tuned for the harness default RDB_WIN=1280x800;
        // at another size the click lands on the veil and the shot still
        // shows the dialog, which is the failure showing itself.
        if which == "update-install" {
            let weak = w.as_weak();
            let t = Box::leak(Box::new(slint::Timer::default()));
            t.start(
                slint::TimerMode::SingleShot,
                std::time::Duration::from_millis(500),
                move || {
                    if let Some(w) = weak.upgrade() {
                        click_at(&w, 520.0, 355.0);
                    }
                },
            );
        }
    } else if which == "update-restarting" {
        // The install as it really unfolds, with Settings → Updates open
        // behind the dialog the whole time (where 0.47.1 aborted in the
        // field): the download lands and opens the dialog, "Install and
        // Relaunch" is clicked through the window, then each macOS install
        // step arrives frames apart, the way `perform_swap`'s `on_step` posts
        // them. The other update screens set their state before the first
        // frame, so none of them re-lays-out the Updates tab mid-install.
        w.set_settings_tab(1);
        w.set_settings_open(true);
        w.set_update_stage("downloading".into());
        w.set_update_progress(0.4);
        let at = |ms: u64, f: Box<dyn Fn(&MainWindow)>| {
            let weak = w.as_weak();
            let t = Box::leak(Box::new(slint::Timer::default()));
            t.start(
                slint::TimerMode::SingleShot,
                std::time::Duration::from_millis(ms),
                move || {
                    if let Some(w) = weak.upgrade() {
                        f(&w);
                    }
                },
            );
        };
        at(
            500,
            Box::new(|w| {
                w.set_update_progress(1.0);
                w.set_update_stage("ready".into());
                w.set_update_ready_open(true);
            }),
        );
        // "Install and Relaunch" at the harness default 1280x800.
        at(1000, Box::new(|w| click_at(w, 802.0, 377.0)));
        for (i, step) in ["Mounting", "Copying", "Replacing", "Relaunching"]
            .into_iter()
            .enumerate()
        {
            at(
                1200 + 200 * i as u64,
                Box::new(move |w| {
                    w.set_update_step(step.into());
                    w.set_update_stage("restarting".into());
                }),
            );
        }
    } else {
        // Banner mid-install.
        w.set_update_stage("restarting".into());
        w.set_update_step("Copying".into());
    }
}

fn schedule_modal_timer(window: &MainWindow, screen: &str) {
    if !matches!(
        screen,
        "modal-db"
            | "modal-conn"
            | "modal-add-mongo"
            | "function"
            | "palette"
            | "update-installing"
            | "update-restarting"
            | "update-ready"
            | "update-install"
            | "whats-new"
            | "settings"
            | "settings-updates"
            | "settings-mcp"
            | "settings-about"
            | "tooltip"
            | "zoom"
            | "shortcuts"
            | "export-menu"
            | "menu-hover"
            | "notch-light"
            | "sidebar-collapsed"
            | "conn-add"
            | "tab-menu"
    ) {
        return;
    }
    let weak = window.as_weak();
    let which = screen.to_string();
    let t4 = Box::leak(Box::new(slint::Timer::default()));
    t4.start(
        slint::TimerMode::SingleShot,
        std::time::Duration::from_millis(1800),
        move || {
            if let Some(w) = weak.upgrade() {
                match which.as_str() {
                    "modal-db" => w.invoke_open_db_modal(),
                    "modal-conn" => w.invoke_open_conn_modal(),
                    "modal-add-mongo" => {
                        w.invoke_open_add_form();
                        w.set_f_engine("MongoDB".into());
                        w.set_f_port("27017".into());
                        w.set_f_import_url("mongodb://root:secret@203.0.113.31:32343/admin?authMechanism=DEFAULT&replicaSet=rs0".into());
                    }
                    "palette" => w.invoke_toggle_palette(),
                    "update-installing" | "update-restarting" | "update-ready" | "update-install"
                    | "whats-new" => {
                        show_update_screen(&w, &which)
                    }
                    // Settings modal: Appearance (0) or Updates (1) tab.
                    // Hover the picker's "+": a Material tooltip inside the
                    // clipped connection card (it used to be cut off there).
                    "tooltip" => {
                        w.window()
                            .dispatch_event(slint::platform::WindowEvent::PointerMoved {
                                position: slint::LogicalPosition::new(516.0, 100.0),
                            });
                    }
                    // Three ⌘+ steps (level 16 ≈ 123%): icons and Material
                    // controls must scale with the text.
                    "zoom" => w.invoke_zoom_step(3),
                    // Keyboard Shortcuts modal (long list; scrolls in a short window).
                    "shortcuts" => w.set_shortcuts_open(true),
                    // Click the picker footer's "Export ▾" so the popup menu
                    // (not reachable any other way) shows in the screenshot.
                    "export-menu" | "menu-hover" | "notch-light" | "sidebar-collapsed"
                    | "conn-add" | "tab-menu" => {
                        show_chrome_screen(&w, &which)
                    }
                    "settings" | "settings-updates" | "settings-mcp" | "settings-about" => {
                        w.set_settings_tab(settings_screen_tab(&which));
                        w.set_settings_open(true);
                    }
                    _ => w.invoke_open_function("uuid_generate_v3".into()),
                }
            }
        },
    );
}

/// "workspace" opens the mock `emiten` fixture; "workspace-<name>" opens
/// that table instead, so the harness can drive a real connection whose
/// tables it cannot know in advance.
fn schedule_workspace_open_timer(window: &MainWindow, screen: &str) {
    // "chart" opens the default table too (not a `workspace-<table>` name).
    if !screen.starts_with("workspace") && screen != "chart" {
        return;
    }
    let weak = window.as_weak();
    let table = match screen.strip_prefix("workspace-") {
        Some(name) if !name.is_empty() => name.to_string(),
        _ => "emiten".to_string(),
    };
    let t2 = Box::leak(Box::new(slint::Timer::default()));
    t2.start(
        slint::TimerMode::SingleShot,
        std::time::Duration::from_millis(1800),
        move || {
            if let Some(w) = weak.upgrade() {
                w.invoke_open_table("".into(), table.as_str().into());
            }
        },
    );
}

/// Polls every 100ms until `cond` holds, then fires `act` once and stops.
/// e2e editing scenarios are layered on the base screens with this instead
/// of a fixed delay, since a fixed delay would race the async
/// connect/browse pipeline.
fn when(window: &MainWindow, cond: ScreenCond, act: ScreenAct) {
    let weak = window.as_weak();
    let t: &'static slint::Timer = Box::leak(Box::new(slint::Timer::default()));
    t.start(
        slint::TimerMode::Repeated,
        std::time::Duration::from_millis(100),
        move || {
            let Some(w) = weak.upgrade() else {
                t.stop();
                return;
            };
            if cond(&w) {
                t.stop();
                act(&w);
            }
        },
    );
}

/// grid loaded with an editable page (pk fetched)
fn grid_ready_cond() -> ScreenCond {
    Rc::new(|w| w.get_grid_cells().row_count() > 0 && !w.get_grid_read_only())
}

fn has_pending_cond() -> ScreenCond {
    Rc::new(|w| w.get_pending_count() > 0)
}

/// Cell-edit scenarios against a freshly loaded grid: the initial edit
/// (shared by four screens) plus each screen's own follow-up once that
/// edit is pending.
fn schedule_grid_edit_scenarios(window: &MainWindow, screen: &str) {
    let grid_ready = grid_ready_cond();
    if matches!(
        screen,
        "workspace-dirty" | "workspace-guard" | "workspace-commit" | "workspace-tabnav"
    ) {
        when(
            window,
            grid_ready.clone(),
            Rc::new(|w| w.invoke_cell_edited(0, 2, "Bayan EDITED".into())),
        );
    }
    match screen {
        "workspace-active-commit" => when(
            window,
            grid_ready.clone(),
            Rc::new(|w| {
                w.invoke_edit_cell(0, 2);
                w.set_editing_value("Bayan ACTIVE SAVE".into());
                w.invoke_commit_edits();
            }),
        ),
        "workspace-detail-commit" => when(
            window,
            grid_ready.clone(),
            Rc::new(|w| {
                w.invoke_stage_cell(
                    0,
                    2,
                    "Bayan Resources — long detail value saved from the right panel".into(),
                );
                w.invoke_commit_edits();
            }),
        ),
        "workspace-long-edit" => when(
            window,
            grid_ready.clone(),
            Rc::new(|w| {
                w.invoke_cell_edited(
                    0,
                    2,
                    "Bayan Resources — a deliberately long inline value remains visible while editing, wraps inside a bounded overlay, and still supports cursor navigation all the way to the final character."
                        .into(),
                );
                w.invoke_edit_cell(0, 2);
            }),
        ),
        "workspace-pointer-edit" => when(
            window,
            grid_ready.clone(),
            Rc::new(|w| {
                use slint::platform::{PointerEventButton, WindowEvent};
                let position = slint::LogicalPosition::new(650.0, 164.0);
                for _ in 0..2 {
                    w.window().dispatch_event(WindowEvent::PointerPressed {
                        position,
                        button: PointerEventButton::Left,
                    });
                    w.window().dispatch_event(WindowEvent::PointerReleased {
                        position,
                        button: PointerEventButton::Left,
                    });
                }
                assert_eq!((w.get_editing_row(), w.get_editing_col()), (0, 2));
            }),
        ),
        _ => {}
    }
    schedule_pending_edit_followups(window, screen);
    schedule_standalone_grid_actions(window, screen, grid_ready);
}

/// Second step for the four screens above: fires once the initial edit is
/// pending, each with its own distinct follow-up action.
fn schedule_pending_edit_followups(window: &MainWindow, screen: &str) {
    let has_pending = has_pending_cond();
    match screen {
        // second pending change: a delete-marked row
        "workspace-dirty" => when(
            window,
            has_pending,
            Rc::new(|w| {
                w.set_selected_row(2);
                w.invoke_mark_delete();
            }),
        ),
        // navigation with pending edits must be refused with a message
        "workspace-guard" => when(window, has_pending, Rc::new(|w| w.invoke_next_page())),
        // full CRUD loop: buffer → WriteOps → mock commit → refetch
        "workspace-commit" => when(window, has_pending, Rc::new(|w| w.invoke_commit_edits())),
        // Tab stores the edited cell and opens the neighbour's editor
        "workspace-tabnav" => when(
            window,
            has_pending,
            Rc::new(|w| w.invoke_cell_advance(0, 3, "TABBED".into(), true)),
        ),
        _ => {}
    }
}

/// Grid actions that don't chain off the shared initial edit above: each
/// applies straight to the freshly loaded grid.
fn schedule_standalone_grid_actions(window: &MainWindow, screen: &str, grid_ready: ScreenCond) {
    match screen {
        "workspace-filter" => when(
            window,
            grid_ready,
            Rc::new(|w| {
                w.set_data_filter_open(true);
                w.set_filter_col("name".into());
                w.set_filter_op("ILIKE".into());
                w.set_grid_filter("mitra".into());
                w.invoke_apply_filter();
            }),
        ),
        "workspace-limit" => when(
            window,
            grid_ready,
            Rc::new(|w| w.invoke_set_limit("25".into())),
        ),
        // Chart view of the loaded grid (column pickers + bars).
        "chart" => when(window, grid_ready, Rc::new(|w| w.set_sql_view_mode(2))),
        "workspace-insert" => when(window, grid_ready, Rc::new(|w| w.invoke_add_row())),
        "workspace-users-bool" | "workspace-users-date" => {
            when(window, grid_ready, Rc::new(|w| w.invoke_add_row()));
            let date = screen == "workspace-users-date";
            when(
                window,
                has_pending_cond(),
                Rc::new(move |w| {
                    let rows = w.get_grid_cells().row_count() / w.get_grid_col_count() as usize;
                    w.invoke_edit_cell(rows.saturating_sub(1) as i32, if date { 4 } else { 3 });
                }),
            );
        }
        _ => {}
    }
}

/// Real UI transition: table browse → global SQL button, and a multi-tab
/// pin-and-switch flow. The fresh query tab must not inherit the table
/// request's loading state.
fn schedule_tab_flow_scenarios(window: &MainWindow, screen: &str) {
    use slint::Model as _;
    match screen {
        "workspace-sql" => when(
            window,
            Rc::new(|w| w.get_active_table() == "emiten"),
            Rc::new(|w| w.invoke_new_tab()),
        ),
        "workspace-tabflow" => {
            when(
                window,
                Rc::new(|w| w.get_active_table() == "emiten" && w.get_tabs().row_count() == 1),
                Rc::new(|w| w.invoke_open_table("".into(), "referral_sources".into())),
            );
            when(
                window,
                Rc::new(|w| {
                    w.get_active_table() == "referral_sources" && w.get_tabs().row_count() == 1
                }),
                Rc::new(|w| {
                    w.invoke_pin_table("".into(), "referral_sources".into());
                    w.invoke_open_table("".into(), "sectors".into());
                }),
            );
            when(
                window,
                Rc::new(|w| w.get_active_table() == "sectors" && w.get_tabs().row_count() == 2),
                Rc::new(|w| w.invoke_new_tab()),
            );
        }
        _ => {}
    }
}

fn schedule_query_tab_switch(window: &MainWindow, load: &PaneTextFn) {
    let load = load.clone();
    sequence(
        window,
        vec![
            (
                "open two queries per pane",
                Rc::new(|_| true),
                Rc::new(move |w| {
                    w.set_connected(true);
                    for pane in 0..=1 {
                        for sql in ["SELECT 1", "SELECT 2"] {
                            w.invoke_new_tab_in_group(pane);
                            load(pane as usize, sql);
                        }
                    }
                }),
            ),
            (
                "switch query tabs",
                Rc::new(|w| w.get_split()),
                Rc::new(check_query_tab_switch),
            ),
        ],
    );
}

fn check_query_tab_switch(w: &MainWindow) {
    use slint::platform::{PointerEventButton, WindowEvent};
    // The window manager may clamp the requested screenshot size.
    let size = w.window().size().to_logical(w.window().scale_factor());
    let left = w.global::<Tokens>().get_sidebar_w();
    let right = left + (size.width - left) * w.get_split_ratio();
    let y = w.get_tab_center_y();
    for (pane, start) in [(0, left), (1, right)] {
        // Stay inside the first tab while crossing the 18px drag threshold.
        let x = start + 50.0;
        let check = |focus, index, sql: &str| {
            let (active, lines) = if pane == 0 {
                (w.get_active_tab(), w.get_editor_lines())
            } else {
                (w.get_p1_active_tab(), w.get_p1_editor_lines())
            };
            let line = lines.row_data(0).unwrap_or_default();
            let text: String = line.iter().map(|span| span.text.to_string()).collect();
            if w.get_active_pane() != focus || active != index || text != sql {
                screen_fail(&format!(
                    "pane {pane}: expected tab {index} ({sql}), got {active} ({text})"
                ));
            }
        };
        let original_pane = w.get_active_pane();
        let position = slint::LogicalPosition::new(x, y);
        let button = PointerEventButton::Left;
        w.window()
            .dispatch_event(WindowEvent::PointerPressed { position, button });
        let position = slint::LogicalPosition::new(x + 24.0, y);
        w.window()
            .dispatch_event(WindowEvent::PointerMoved { position });
        if w.get_tab_drag_source() != pane {
            screen_fail(&format!("drag missed pane {pane} at ({x}, {y})"));
        }
        w.window()
            .dispatch_event(WindowEvent::PointerReleased { position, button });
        check(original_pane, 1, "SELECT 2");
        // Click at the release point so Slint does not count a double-click (rename).
        click_at(w, position.x, position.y);
        check(pane, 0, "SELECT 1");
        click_at(w, x + 120.0, y);
        check(pane, 1, "SELECT 2");
    }
}

fn schedule_sql_editor_scenarios(window: &MainWindow, screen: &str, load_editor_text: &PaneTextFn) {
    match screen {
        // ⌘A select-all: the whole query gets the selection tint
        "sql-select" => when(
            window,
            Rc::new(|w| !w.get_query_text().trim().is_empty()),
            Rc::new(|w| {
                w.invoke_editor_key("a".into(), true, false, false);
            }),
        ),
        // a query with zero rows shows the empty state, not a blank pane
        "sql-empty" => {
            let load = load_editor_text.clone();
            when(
                window,
                Rc::new(|w| !w.get_results_meta().is_empty()),
                Rc::new(move |w| {
                    load(0, "SELECT * FROM emiten OFFSET 99999");
                    w.invoke_run_query();
                }),
            );
        }
        // ⌘F find bar: highlights the first match of a term
        "sql-find" => when(
            window,
            Rc::new(|w| !w.get_query_text().trim().is_empty()),
            Rc::new(|w| {
                w.invoke_toggle_find();
                w.set_find_text("sector".into());
                w.invoke_find_changed("sector".into());
            }),
        ),
        // multi-statement run: status reads "N statements · …"
        "sql-multi" => {
            let load = load_editor_text.clone();
            when(
                window,
                Rc::new(|w| !w.get_results_meta().is_empty()),
                Rc::new(move |w| {
                    load(0, "SELECT 1;\nSELECT * FROM emiten LIMIT 5;");
                    w.invoke_run_query();
                }),
            );
        }
        _ => {}
    }
}
