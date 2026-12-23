use crate::{
    dev::{
        app_groups::AppGroupsApi,
        app_ids::{AppIdsApi, Profile},
        developer_session::DeveloperSession,
        devices::DevicesApi,
        device_type::DeveloperDeviceType,
        teams::{DeveloperTeam, TeamsApi},
    },
    sideload::{
        TeamSelection,
        application::{Application, SpecialApp},
        builder::{ExtensionsBehavior, ExtensionsBehaviorSelection, MaxCertsBehavior},
        cert_identity::CertificateIdentity,
        sign,
    },
    util::{
        callbacks::{ExtensionsBehaviorCallback, MaxCertsCallback},
        device::IdeviceInfo,
        storage::SideloadingStorage,
    },
};

use std::path::PathBuf;

use apple_codesign_quick::ProvisioningProfile;
use idevice::provider::IdeviceProvider;
use plist::Dictionary;
use rootcause::{option_ext::OptionExt, prelude::*};
use tracing::info;

pub struct Sideloader<C: MaxCertsCallback, E: ExtensionsBehaviorCallback> {
    team_selection: TeamSelection,
    storage: Box<dyn SideloadingStorage>,
    dev_session: DeveloperSession,
    machine_name: String,
    apple_email: String,
    max_certs_behavior: MaxCertsBehavior<C>,
    extensions_behavior: ExtensionsBehaviorSelection<E>,
    delete_app_after_install: bool,
    team: Option<DeveloperTeam>,
}

impl<C: MaxCertsCallback, E: ExtensionsBehaviorCallback> Sideloader<C, E> {
    /// Construct a new `Sideloader` instance with the provided configuration
    ///
    /// See [`crate::sideload::SideloaderBuilder`] for more details and a more convenient way to construct a `Sideloader`.
    pub fn new(
        dev_session: DeveloperSession,
        apple_email: String,
        team_selection: TeamSelection,
        max_certs_behavior: MaxCertsBehavior<C>,
        machine_name: String,
        storage: Box<dyn SideloadingStorage>,
        extensions_behavior: ExtensionsBehaviorSelection<E>,
        delete_app_after_install: bool,
    ) -> Self {
        Sideloader {
            team_selection,
            storage,
            dev_session,
            machine_name,
            apple_email,
            max_certs_behavior,
            extensions_behavior,
            delete_app_after_install,
            team: None,
        }
    }

    /// Sign the app at the provided path and return the path to the signed app bundle (in a temp dir). To sign and install, see [`Self::install_app`].
    /// `pairing_file` is the optional pairing file to be encrypted and placed in the bundle if installing AltStore.
    /// `device_udid` is the optional device UDID to be used for AltStore pairing file injection.
    pub async fn sign_app<F, Fut>(
        &mut self,
        app_path: PathBuf,
        team: Option<DeveloperTeam>,
        // this will be replaced with proper entitlement handling later
        increased_memory_limit: bool,
        progress_callback: Option<F>,
        pairing_file: Option<&[u8]>,
        device_udid: Option<&str>,
        resolved_identity: Option<CertificateIdentity>,
        tvos: bool,
        app_id_override: Option<&str>,
        require_existing_app_id: bool,
    ) -> Result<(PathBuf, Option<SpecialApp>, String), Report>
    where
        F: Fn(f32) -> Fut,
        Fut: Future<Output = ()>,
    {
        let team = match team {
            Some(t) => t,
            None => self.get_team().await?,
        };
        let cert_identity = if let Some(identity) = resolved_identity {
            identity
        } else {
            CertificateIdentity::retrieve(
            &self.machine_name,
            &self.apple_email,
            &mut self.dev_session,
            &team,
            self.storage.as_ref(),
            &self.max_certs_behavior,
        )
        .await
        .context("Failed to retrieve certificate identity")?
        };

        if let Some(callback) = &progress_callback {
            callback(0.1).await;
        }

        let mut app = Application::new(app_path)?;
        let profile_platform = tvos.then_some(DeveloperDeviceType::Tvos);
        let special = (!tvos).then(|| app.get_special_app()).flatten();

        let main_bundle_id = app.main_bundle_id()?;
        let main_app_name = app.main_app_name()?;
        let main_app_id_str = app_id_override.map(str::to_owned)
            .unwrap_or_else(|| format!("{}.{}", main_bundle_id, team.team_id));
        app.update_bundle_id(&main_bundle_id, &main_app_id_str)?;

        let extensions_behavior = self
            .extensions_behavior
            .behavior(app.bundle.app_extensions())
            .await?;
        // The Apple TV app and its Top Shelf extension must share a registered container.
        // Opt in explicitly so regular tvOS apps keep their existing signing path.
        let top_shelf_bundle_id = format!("{main_app_id_str}.topshelf");
        let top_shelf_shared = tvos
            && app.bundle.app_info.get("TopShelfSharedContainer").and_then(plist::Value::as_boolean) == Some(true)
            && app.bundle.app_extensions().iter().any(|extension| {
                extension.bundle_identifier() == Some(top_shelf_bundle_id.as_str())
                    && extension.app_info.get("NSExtension").and_then(plist::Value::as_dictionary)
                        .and_then(|info| info.get("NSExtensionPointIdentifier"))
                        .and_then(plist::Value::as_string) == Some("com.apple.tv-top-shelf")
            });
        if top_shelf_shared && !matches!(&extensions_behavior, ExtensionsBehavior::RegisterAll) {
            bail!("Sign the Apple TV app and its Top Shelf extension with individual profiles.");
        }
        let top_shelf_group = top_shelf_shared.then(|| format!("group.{main_app_id_str}"));
        let mut app_ids = if require_existing_app_id {
            let existing = &main_app_id_str;
            let app_ids = self.dev_session.list_app_ids(&team, None).await?;
            let app_id = app_ids.app_ids.into_iter().find(|id| &id.identifier == existing &&
                id.expiration_date.is_none_or(|date| std::time::SystemTime::from(date) > std::time::SystemTime::now()))
                .context("Apple no longer lists the selected App ID as active. Review App IDs again.")?;
            if top_shelf_shared {
                app.register_app_ids(&extensions_behavior, &mut self.dev_session, &team).await?
            } else {
                vec![app_id]
            }
        } else {
            app.register_app_ids(&extensions_behavior, &mut self.dev_session, &team).await?
        };
        let main_app_id = match app_ids
            .iter()
            .find(|app_id| app_id.identifier == main_app_id_str)
        {
            Some(id) => id,
            None => {
                bail!(
                    "Main app ID {} not found in registered app IDs",
                    main_app_id_str
                );
            }
        }
        .clone();

        if !tvos {
            let group_identifier = format!(
                "group.{}",
                if Some(SpecialApp::SideStoreLc) == special {
                    format!("com.SideStore.SideStore.{}", team.team_id)
                } else {
                    main_app_id_str.clone()
                }
            );

            let app_group = self
                .dev_session
                .ensure_app_group(&team, &main_app_name, &group_identifier, None)
                .await?;

            for app_id in app_ids.iter_mut() {
                app_id
                    .ensure_group_feature(&mut self.dev_session, &team)
                    .await?;

                self.dev_session
                    .assign_app_group(&team, &app_group, app_id, None)
                    .await?;

                if increased_memory_limit {
                    self.dev_session
                        .add_increased_memory_limit(&team, app_id)
                        .await?;
                }
            }

            // Expose the assigned App Group in Info.plist for both the app and its extensions
            // so apps checking ALTAppGroups (such as widgets) always find the rewritten group ID.
            let alt_groups = plist::Value::Array(vec![plist::Value::String(group_identifier.clone())]);
            app.bundle.app_info.insert("ALTAppGroups".to_string(), alt_groups.clone());
            for ext in app.bundle.app_extensions_mut() {
                ext.app_info.insert("ALTAppGroups".to_string(), alt_groups.clone());
            }

            app.apply_special_app_behavior(
                &special,
                &group_identifier,
                &cert_identity,
                pairing_file,
                device_udid,
            )
            .await
            .context("Failed to modify app bundle")?;
        }

        if let Some(group) = top_shelf_group.as_deref() {
            if !app_ids.iter().any(|id| id.identifier == top_shelf_bundle_id) {
                bail!("Apple did not return an App ID for the Top Shelf extension.");
            }
            let group_name = format!("{main_app_name} Top Shelf");
            let app_group = self.dev_session.ensure_app_group(&team, &group_name, group, None)
                .await.context("Failed to create the Top Shelf App Group")?;
            for app_id in app_ids.iter_mut().filter(|id| {
                id.identifier == main_app_id_str || id.identifier == top_shelf_bundle_id
            }) {
                app_id.ensure_group_feature(&mut self.dev_session, &team).await?;
                self.dev_session.assign_app_group(&team, &app_group, app_id, None)
                    .await.context("Failed to assign the Top Shelf App Group")?;
            }
        }

        if let Some(callback) = &progress_callback {
            callback(0.15).await;
        }

        info!("App IDs configured");

        let main_provisioning_profile = self
            .dev_session
            .download_team_provisioning_profile(&team, &main_app_id, profile_platform.clone())
            .await?;

        validate_profile(&main_provisioning_profile, &main_app_id_str, &team, &cert_identity, device_udid)?;
        if let Some(group) = top_shelf_group.as_deref() {
            let profile = ProvisioningProfile::parse(main_provisioning_profile.encoded_profile.as_ref())?;
            validate_top_shelf_group(profile.entitlements(), group, &main_app_id_str)?;
        }
        let mut provisioning_profiles: Vec<(String, Profile, Dictionary)> = Vec::new();

        match extensions_behavior {
            ExtensionsBehavior::ReuseMain => {
                // For each extension bundle id, push the main provisioning profile and entitlements to the provisioning_profiles vector
                let main_entitlements =
                    ProvisioningProfile::parse(main_provisioning_profile.encoded_profile.as_ref())?
                        .entitlements()
                        .clone();
                let extensions = app.bundle.app_extensions();
                for ext in extensions {
                    provisioning_profiles.push((
                        ext.bundle_identifier().unwrap_or_default().to_string(),
                        main_provisioning_profile.clone(),
                        main_entitlements.clone(),
                    ));
                }
            }
            ExtensionsBehavior::RegisterAll => {
                for id in app_ids
                    .into_iter()
                    .filter(|id| id.identifier != main_app_id.identifier)
                {
                    let bundle_id = id.identifier.clone();

                    let profile = self
                        .dev_session
                        .download_team_provisioning_profile(&team, &id, profile_platform.clone())
                        .await
                        .context(format!(
                            "Failed to download provisioning profile for {}",
                            bundle_id
                        ))?;

                    if tvos {
                        validate_profile(&profile, &bundle_id, &team, &cert_identity, device_udid)?;
                    }
                    let parsed_profile =
                        ProvisioningProfile::parse(profile.encoded_profile.as_ref())?;
                    let entitlements = parsed_profile.entitlements().clone();

                    if bundle_id == top_shelf_bundle_id && let Some(group) = top_shelf_group.as_deref() {
                        validate_top_shelf_group(&entitlements, group, &bundle_id)?;
                    }

                    provisioning_profiles.push((bundle_id, profile, entitlements));
                }
            }
        }

        if let Some(callback) = &progress_callback {
            callback(0.2).await;
        }

        info!("Acquired provisioning profile");

        app.bundle.write_info()?;
        for ext in app.bundle.app_extensions_mut() {
            ext.write_info()?;
        }
        for ext in app.bundle.frameworks_mut() {
            ext.write_info()?;
        }

        // isideload_vfs::fs::write(
        //     app.bundle.bundle_dir.join("embedded.mobileprovision"),
        //     provisioning_profile.encoded_profile.as_ref(),
        // )?;

        if let Some(callback) = &progress_callback {
            callback(0.3).await;
        }

        sign::sign(
            &mut app,
            &cert_identity,
            &main_provisioning_profile,
            &mut provisioning_profiles,
            &special,
            &team,
            progress_callback,
        )
        .await
        .context("Failed to sign app")?;

        info!("App signed!");

        Ok((app.bundle.bundle_dir.clone(), special, cert_identity.get_serial_number()))
    }

    #[cfg(feature = "install")]
    /// Sign and install an app to a device.
    /// This is more intended to be a helper function for simple use cases, for more complex scenarios you should call `sign_app` and `install_app` separately.
    /// `pairing_file` is the optional pairing file to be encrypted and placed in the bundle if installing AltStore.
    /// `device_udid` is the optional device UDID to be used for AltStore pairing file injection.
    pub async fn install_app<F, Fut>(
        &mut self,
        device_provider: &impl IdeviceProvider,
        app_path: PathBuf,
        // this is gross but will be replaced with proper entitlement handling later
        increased_memory_limit: bool,
        progress_callback: Option<F>,
        pairing_file: Option<&[u8]>,
    ) -> Result<Option<SpecialApp>, Report>
    where
        F: Fn(f32) -> Fut,
        Fut: Future<Output = ()>,
    {
        let device_info = IdeviceInfo::from_device(device_provider).await?;

        let team = self.get_team().await?;
        self.dev_session
            .ensure_device_registered(&team, &device_info.name, &device_info.udid, None)
            .await?;

        let (signed_app_path, special_app, _) = self
            .sign_app(
                app_path,
                Some(team),
                increased_memory_limit,
                progress_callback,
                pairing_file,
                Some(&device_info.udid),
                None,
                false,
                None,
                false,
            )
            .await?;

        info!("Transferring App...");

        let last_logged_progress = std::sync::Arc::new(std::sync::Mutex::new(0));
        crate::sideload::install::install_app(device_provider, &signed_app_path, |progress| {
            let mut last_progress = last_logged_progress.lock().unwrap();
            if progress >= *last_progress + 10 {
                *last_progress = progress;
                info!("Installing: {}%", progress);
            }
        })
        .await
        .context("Failed to install app on device")?;

        if self.delete_app_after_install
            && let Err(e) = isideload_vfs::fs::remove_dir_all(signed_app_path)
        {
            tracing::warn!("Failed to remove temporary signed app file: {}", e);
        }

        Ok(special_app)
    }

    /// Get the developer team according to the configured team selection behavior
    pub async fn get_team(&mut self) -> Result<DeveloperTeam, Report> {
        if let Some(team) = &self.team {
            return Ok(team.clone());
        }
        let teams = self.dev_session.list_teams().await?;
        let team = match teams.len() {
            0 => {
                bail!("No developer teams available")
            }
            1 => teams.into_iter().next().ok_or_report()?,
            _ => {
                info!(
                    "Multiple developer teams found, {} as per configuration",
                    self.team_selection
                );
                match &self.team_selection {
                    TeamSelection::First => teams.into_iter().next().ok_or_report()?,
                    TeamSelection::PromptOnce(prompt_fn)
                    | TeamSelection::PromptAlways(prompt_fn) => {
                        let selection =
                            prompt_fn(&teams).ok_or_else(|| report!("No team selected"))?;
                        teams
                            .into_iter()
                            .find(|t| t.team_id == selection)
                            .ok_or_else(|| report!("No team found with ID {}", selection))?
                    }
                }
            }
        };
        if !matches!(&self.team_selection, TeamSelection::PromptAlways(_)) {
            self.team = Some(team.clone());
        }
        Ok(team)
    }

    pub fn get_dev_session(&mut self) -> &mut DeveloperSession {
        &mut self.dev_session
    }

    pub fn get_email(&self) -> &str {
        &self.apple_email
    }
}


fn validate_top_shelf_group(entitlements: &Dictionary, group: &str, bundle_id: &str) -> Result<(), Report> {
    let allowed = entitlements.get("com.apple.security.application-groups")
        .and_then(plist::Value::as_array)
        .is_some_and(|groups| groups.iter().any(|entry| entry.as_string() == Some(group)));
    if !allowed {
        bail!("Apple's provisioning profile for {bundle_id} does not include the Top Shelf App Group.");
    }
    Ok(())
}

// Validate the profile Apple returned before allowing the signer to use it.
pub fn validate_profile(
    profile: &Profile,
    bundle_id: &str,
    team: &DeveloperTeam,
    identity: &CertificateIdentity,
    udid: Option<&str>,
) -> Result<(), Report> {
    use x509_cert::der::Encode;
    let profile = ProvisioningProfile::parse(profile.encoded_profile.as_ref())?;
    let expected = format!("{}.{bundle_id}", team.team_id);
    if profile.entitlements().get("application-identifier").and_then(plist::Value::as_string)
        != Some(expected.as_str()) {
        bail!("Apple returned a provisioning profile for a different app: expected {expected}");
    }

    let cert = identity.certificate.to_der()?;
    let includes_cert = profile.plist().get("DeveloperCertificates")
        .and_then(plist::Value::as_array).is_some_and(|certificates| {
            certificates.iter().any(|entry| entry.as_data() == Some(cert.as_slice()))
        });
    if !includes_cert {
        bail!("Apple's provisioning profile does not include the selected signing certificate");
    }
    if let Some(udid) = udid {
        let expected = udid.replace('-', "");
        let includes_device = profile.plist().get("ProvisionedDevices")
            .and_then(plist::Value::as_array).is_some_and(|devices| {
                devices.iter().filter_map(plist::Value::as_string)
                    .any(|value| value.replace('-', "").eq_ignore_ascii_case(&expected))
            });
        if !includes_device {
            bail!("Apple's provisioning profile does not include this device");
        }
    }
    Ok(())
}
