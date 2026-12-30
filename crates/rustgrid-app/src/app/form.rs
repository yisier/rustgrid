use super::*;

impl AppView {
    /// Write one field's edited text into the open form. Called from the input's change
    /// callback, so it must not read the input entity back (it is borrowed during the update).
    pub(super) fn set_form_field(
        &mut self,
        field: FormField,
        text: &str,
        cx: &mut Context<'_, Self>,
    ) {
        if let Some(form) = self.form.as_mut() {
            form.set_value(field, text.to_string());
        }
        // Editing a flagged field clears its "required" marker.
        self.form_errors.remove(&field);
        cx.notify();
    }

    /// Store one engine-specific connection option, keyed by its `profile.options` key.
    pub(super) fn set_form_option(&mut self, key: &str, text: &str, cx: &mut Context<'_, Self>) {
        if let Some(form) = self.form.as_mut() {
            form.set_option(key, text.to_string());
        }
        cx.notify();
    }

    /// The focus handle of the next (`shift == false`) or previous form field.
    pub(super) fn form_neighbor(
        &mut self,
        field: FormField,
        shift: bool,
        cx: &mut Context<'_, Self>,
    ) -> Option<FocusHandle> {
        let inputs = self.form_inputs.as_ref()?;
        let position = FORM_FIELDS.iter().position(|item| *item == field)?;
        let target = if shift {
            FORM_FIELDS[(position + FORM_FIELDS.len() - 1) % FORM_FIELDS.len()]
        } else {
            FORM_FIELDS[(position + 1) % FORM_FIELDS.len()]
        };
        Some(inputs.get(target).read(cx).focus_handle())
    }

    /// Validate the required fields before 测试连接 / 保存并连接. Returns `true` when the form is
    /// invalid: the empty fields are flagged inline and the page with the error is shown so the
    /// markers are visible. The current page is validated first — it stays put when it is the one
    /// holding the error, and only jumps to the first page with one otherwise.
    fn validate_form(&mut self, cx: &mut Context<'_, Self>) -> bool {
        let missing = self
            .form
            .as_ref()
            .map(|form| form.missing_required())
            .unwrap_or_default();
        let tunnel_missing = self
            .form
            .as_ref()
            .map(missing_tunnel_fields)
            .unwrap_or_default();
        let remote_missing = self
            .form
            .as_ref()
            .is_some_and(ConnectionForm::remote_host_missing);
        if missing.is_empty() && tunnel_missing.is_empty() && !remote_missing {
            self.form_errors.clear();
            self.form_tunnel_errors.clear();
            self.form_remote_errors = false;
            return false;
        }
        self.cancel_test_attempt();
        let general_has_error = !missing.is_empty();
        let tunnel_has_error = !tunnel_missing.is_empty();
        self.form_remote_errors = remote_missing;
        self.form_errors = missing.into_iter().collect();
        self.form_tunnel_errors = tunnel_missing;
        // Validate the page the user is looking at first: stay on it when it is the one with the
        // error, and only jump to the first page that has one (常规 before 隧道) when the current
        // page is fine.
        let current = self
            .form
            .as_ref()
            .map(|form| form.page)
            .unwrap_or(ConnectionPage::General);
        let target = match current {
            ConnectionPage::General if general_has_error => ConnectionPage::General,
            ConnectionPage::Tunnel if tunnel_has_error => ConnectionPage::Tunnel,
            ConnectionPage::Remote if remote_missing => ConnectionPage::Remote,
            _ if general_has_error => ConnectionPage::General,
            _ if tunnel_has_error => ConnectionPage::Tunnel,
            _ if remote_missing => ConnectionPage::Remote,
            _ => current,
        };
        if let Some(form) = self.form.as_mut() {
            // Never jump to a page this driver (or the current optional transport) does not show.
            form.page = if form.visible_pages().contains(&target) {
                target
            } else {
                ConnectionPage::General
            };
        }
        cx.notify();
        true
    }

    /// Abort any in-flight 测试连接 / 保存并连接 attempt and return the form to idle.
    pub(super) fn cancel_test_attempt(&mut self) {
        if let Some(handle) = self.test_abort.take() {
            handle.abort();
        }
        self.test_generation = self.test_generation.wrapping_add(1);
        self.test_status = TestStatus::Idle;
    }

    /// Mark the start of a new connect attempt and return the token its completion must match.
    fn begin_test_attempt(&mut self) -> u64 {
        if let Some(handle) = self.test_abort.take() {
            handle.abort();
        }
        self.test_generation = self.test_generation.wrapping_add(1);
        self.test_status = TestStatus::Testing;
        self.test_generation
    }

    /// The footer's 停止 button: stop waiting for a hanging connection attempt.
    pub(super) fn stop_test(&mut self, cx: &mut Context<'_, Self>) {
        self.cancel_test_attempt();
        cx.notify();
    }

    pub(super) fn save_form(&mut self, cx: &mut Context<'_, Self>) {
        if matches!(self.test_status, TestStatus::Testing) {
            return;
        }
        if self.validate_form(cx) {
            return;
        }
        let (profile, password, password_saved) = {
            let Some(form) = self.form.as_ref() else {
                return;
            };
            let password = if form.password.is_empty() {
                None
            } else {
                Some(form.password.clone())
            };
            let password_saved = form.save_password
                && (password.is_some() || !form.settings.remote.secret.is_empty());
            (form.to_profile(), password, password_saved)
        };

        let duplicate =
            self.connections.iter().enumerate().any(|(index, node)| {
                Some(index) != self.editing && node.profile.name == profile.name
            });
        if duplicate {
            self.test_status = TestStatus::Failed(t!("form.duplicate_name").to_string());
            cx.notify();
            return;
        }

        if let Some(index) = self.editing.take() {
            // Reconnecting resets the session (closes grids/designers and drops query results), so
            // only do it when something that affects the connection actually changed.
            let transport_unchanged = self.connections.get(index).is_some_and(|node| {
                connection_transport_matches(node, &profile, &password, true)
                    && node.password_saved == password_saved
            });
            let visible_databases_changed = self.connections.get(index).is_some_and(|node| {
                node.profile.settings.visible_databases != profile.settings.visible_databases
            });
            if let Some(node) = self.connections.get_mut(index) {
                let mut profile = profile;
                profile.id = node.profile.id.clone();
                node.profile = profile;
                node.password = password;
                node.password_saved = password_saved;
            }
            self.close_connection_window(cx);

            self.persist_profiles(cx);
            self.persist_secrets(cx);

            if transport_unchanged && !visible_databases_changed {
                // Nothing the live connection depends on changed; keep the session intact.
                cx.notify();
                return;
            }
            if transport_unchanged && visible_databases_changed {
                // Only the visible-database filter changed: reload the tree list without
                // tearing down the active connection or open grids.
                if matches!(
                    self.connections.get(index).map(|node| &node.status),
                    Some(ConnectionStatus::Connected(_))
                ) {
                    self.load_databases(index, cx);
                } else {
                    cx.notify();
                }
                return;
            }
            self.toast(
                ToastKind::Info,
                t!("connection.session_reset").to_string(),
                cx,
            );
            self.disconnect(index, cx);
            self.connect(index, cx);
            cx.notify();
            return;
        }

        // A new connection is only added once it actually connects; a failed
        // attempt keeps the dialog open with the error instead of adding an
        // unusable entry to the sidebar.
        let Some(driver) = self.registry.get(&profile.driver) else {
            self.test_status = TestStatus::Failed(t!("error.driver_missing").to_string());
            cx.notify();
            return;
        };

        let settings = match self.resolve_remote(profile.clone()) {
            Ok(resolved) => resolved.settings,
            Err(message) => {
                self.test_status = TestStatus::Failed(message);
                cx.notify();
                return;
            }
        };

        let generation = self.begin_test_attempt();
        cx.notify();

        let config = ConnectionConfig {
            driver: profile.driver.clone(),
            host: profile.host.clone(),
            port: profile.port,
            username: profile.username.clone(),
            password: password.clone(),
            database: profile.database.clone(),
            options: profile.options.clone(),
            settings,
        };
        let runtime = self.runtime.clone();
        let join =
            runtime.spawn(async move { rustgrid_remote::connect(driver.as_ref(), &config).await });
        self.test_abort = Some(join.abort_handle());
        cx.spawn(async move |this, cx| {
            let result = match join.await {
                Ok(inner) => inner,
                Err(error) if error.is_cancelled() => return,
                Err(error) => Err(Error::other(error)),
            };

            let _ = this.update(cx, |view, cx| {
                if view.test_generation != generation {
                    if let Ok(connection) = result {
                        let runtime = view.runtime.clone();
                        runtime.spawn(async move {
                            let _ = connection.close().await;
                        });
                    }
                    return;
                }
                view.test_abort = None;
                match result {
                    Ok(connection) => {
                        let profile_id = profile.id.clone();
                        view.connections.push(ConnectionNode {
                            profile,
                            password,
                            password_saved,
                            status: ConnectionStatus::Connected(Arc::from(connection)),
                            databases: Loadable::Idle,
                            expanded: true,
                        });
                        let index = view.connections.len() - 1;

                        view.add_connection_to_active_workspace(&profile_id, cx);

                        let target_group = view.pending_group.take();
                        view.add_connection_to_tree(profile_id, target_group);

                        view.persist_profiles(cx);
                        view.persist_secrets(cx);
                        view.persist_settings();

                        view.close_connection_window(cx);
                        view.load_databases(index, cx);
                    }
                    Err(error) => {
                        view.test_status = TestStatus::Failed(super::widgets::error_text(&error));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    pub(super) fn test_form(&mut self, cx: &mut Context<'_, Self>) {
        if matches!(self.test_status, TestStatus::Testing) {
            return;
        }
        if self.validate_form(cx) {
            return;
        }
        let Some(form) = self.form.as_ref() else {
            return;
        };

        let profile = form.to_profile();
        let password = if form.password.is_empty() {
            None
        } else {
            Some(form.password.clone())
        };

        let Some(driver) = self.registry.get(&profile.driver) else {
            self.test_status = TestStatus::Failed(t!("error.driver_missing").to_string());
            cx.notify();
            return;
        };

        let settings = match self.resolve_remote(profile.clone()) {
            Ok(resolved) => resolved.settings,
            Err(message) => {
                self.test_status = TestStatus::Failed(message);
                cx.notify();
                return;
            }
        };

        let generation = self.begin_test_attempt();
        self.db_sql_anchor = 0;
        self.db_sql_cursor = 0;
        cx.notify();

        let config = ConnectionConfig {
            driver: profile.driver.clone(),
            host: profile.host.clone(),
            port: profile.port,
            username: profile.username.clone(),
            password,
            database: profile.database.clone(),
            options: profile.options.clone(),
            settings,
        };
        let runtime = self.runtime.clone();
        let join =
            runtime.spawn(async move { rustgrid_remote::connect(driver.as_ref(), &config).await });
        self.test_abort = Some(join.abort_handle());
        cx.spawn(async move |this, cx| {
            let status = match join.await {
                Ok(Ok(connection)) => {
                    let _ = runtime.spawn(async move { connection.close().await }).await;
                    TestStatus::Success
                }
                Ok(Err(error)) => TestStatus::Failed(super::widgets::error_text(&error)),
                Err(error) if error.is_cancelled() => return,
                Err(error) => TestStatus::Failed(super::widgets::error_text(&Error::other(error))),
            };

            let _ = this.update(cx, |view, cx| {
                if view.test_generation != generation {
                    return;
                }
                view.test_abort = None;
                view.test_status = status;
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn submit_password(&mut self, cx: &mut Context<'_, Self>) {
        let Some(prompt) = self.password_prompt.take() else {
            return;
        };

        let index = prompt.index;
        let password = if prompt.password.is_empty() {
            None
        } else {
            Some(prompt.password)
        };
        let password_saved = prompt.save_password && password.is_some();

        if let Some(node) = self.connections.get_mut(index) {
            node.password = password;
            node.password_saved = password_saved;
            node.status = ConnectionStatus::Disconnected;
        }

        self.persist_secrets(cx);
        self.connect(index, cx);
        cx.notify();
    }
}

/// Whether `node`'s live transport parameters match `profile` + `password` when ignoring
/// `visible_databases` and generated ids.
pub(super) fn connection_transport_matches(
    node: &ConnectionNode,
    profile: &rustgrid_core::ConnectionProfile,
    password: &Option<String>,
    check_name: bool,
) -> bool {
    let mut old = node.profile.clone();
    let mut new = profile.clone();
    old.id.clear();
    new.id.clear();
    old.settings.visible_databases.clear();
    new.settings.visible_databases.clear();
    if !check_name {
        old.name.clear();
        new.name.clear();
    }
    // `Debug` leaves the SSH secret out, so it is compared on its own.
    old.settings == new.settings
        && format!("{old:?}") == format!("{new:?}")
        && node.password == *password
}

/// The required fields of the active tunnel layer that are empty. The window edits a single layer
/// (the first), so only that one is validated.
pub(super) fn missing_tunnel_fields(
    form: &ConnectionForm,
) -> BTreeSet<connection_form::TunnelField> {
    let mut missing = BTreeSet::new();
    let Some(layer) = form.settings.tunnel.first() else {
        return missing;
    };
    if layer.host.trim().is_empty() {
        missing.insert(connection_form::TunnelField::Host);
    }
    if layer.port == 0 {
        missing.insert(connection_form::TunnelField::Port);
    }
    if layer.kind == TunnelKind::Ssh
        && layer.auth == TunnelAuth::KeyFile
        && layer.key_path.trim().is_empty()
    {
        missing.insert(connection_form::TunnelField::KeyPath);
    }
    missing
}
