(() => {
    if (location.origin !== "http://127.0.0.1:18784" && !globalThis.tailscaleRelayWebBridge) return;
    const bridge = (globalThis.tailscaleRelayWebBridge ?? window.webkit.messageHandlers.signatureCompte);
    const controls = new WeakSet();
    const cheminApps = "/?view=apps";

    function element(tag, text, className) {
        const n = document.createElement(tag);
        if (text) n.textContent = text;
        if (className) n.className = className;
        return n;
    }

    function dateApp(value) {
        if (!value) return "—";
        const date = new Date(Number(value) * (Number(value) < 1e11 ? 1000 : 1));
        return isNaN(date.getTime()) ? "—" : new Intl.DateTimeFormat(document.documentElement.lang, {
            dateStyle: "medium",
        }).format(date);
    }

    function signingExpiry(secondes) {
        const date = dateApp(secondes);
        if (date === "—") return ["Signature Expires", "Unknown"];
        const timestamp = Number(secondes);
        const fin = timestamp < 1e11 ? timestamp * 1000 : timestamp;
        const reste = fin - Date.now();
        const jour = 86_400_000;
        const niveau = reste <= jour ? "critical" : reste <= 3 * jour ? "soon" : "valid";
        const value = element("time", date, "sr-expiry-date " + niveau);
        value.dateTime = new Date(fin).toISOString();
        const jours = Math.ceil(reste / jour);
        const delai = reste <= 0 ? "Expired"
            : reste < jour ? "Less than a day left" : jours === 1 ? "1 day left" : `${jours} days left`;
        value.title = delai;
        value.setAttribute("aria-label", `${date}. ${delai}.`);
        const labelText = reste <= 0 ? "Signature Expired" : niveau === "valid" ? "Signature Expires" : "Signature Expires Soon";
        return [labelText, value];
    }

    function appStatus(app) {
        if (app.signingRepair) return ["Re-signing required", "job-failed"];
        if (app.installedAt) return ["Installed", "job-done"];
        switch (app.installStatus) {
            case "failed": return ["Installation failed", "job-failed"];
            case "running": return ["Installing…", "job-running"];
            case "queued": return ["Installation queued", "job-queued"];
            default: return ["Not installed", "job-queued"];
        }
    }

    function documentDialog(app, deleting = false) {
        return new Promise(resolve => {
            const dialog = element("dialog", "", "sr-certificate-review sr-package-dialog sr-documents-dialog");
            const title = element("h2", deleting ? `Delete ${app.name || "this app"}?` : `Documents · ${app.name || "App"}`);
            title.id = "sr-documents-dialog-title";
            dialog.setAttribute("aria-labelledby", title.id);
            const status = element("p", "Checking Apple File Sharing…");
            status.setAttribute("role", "status");
            const actions = element("div", "", "sr-actions");
            const cancel = button(deleting ? "Cancel" : "Close", () => dialog.close());
            cancel.autofocus = true;
            const label = element("label", "Restore from backup");
            const select = element("select");
            label.append(select);
            label.hidden = true;
            let busy = false;
            let choice = null;
            let shared = false;
            const { requete } = globalThis.tailscaleRelayJobs;
            const call = (action, snapshot = "", timeout = 45000) =>
                requete("app_documents", { app_id: app.id, action, snapshot }, AbortSignal.timeout(timeout));
            async function list() {
                const data = await call("status");
                select.replaceChildren();
                for (const entry of data.snapshots) {
                    const date = new Date(entry.created * 1000).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" });
                    select.append(new Option(`${date} · ${entry.files} ${entry.files === 1 ? "file" : "files"}`, entry.id));
                }
                label.hidden = !select.options.length;
                restore.disabled = !shared || !select.options.length;
            }
            function errorMessage(error, fallback) {
                const raw = error?.message || "";
                if (raw.startsWith("ServerError|")) {
                    const detail = raw.slice("ServerError|".length);
                    if (detail.includes("InstallationLookupFailed")) {
                        return "Apple File Sharing could not open this app’s Documents. The app must have file sharing enabled.";
                    }
                    return detail;
                }
                try {
                    const json = JSON.parse(raw);
                    return json.ServerError || json.error || fallback;
                } catch { return fallback; }
            }
            const backup = button(deleting ? "Back Up and Delete" : "Back Up Documents", async () => {
                if (busy || !shared) return;
                busy = true;
                backup.disabled = restore.disabled = cancel.disabled = true;
                if (remove) remove.disabled = true;
                status.textContent = "Backing up shared documents…";
                try {
                    const data = await call("backup", "", 650000);
                    if (deleting) {
                        choice = "backedUp";
                        dialog.close();
                    } else {
                        status.textContent = `Backup saved · ${data.snapshot.files} ${data.snapshot.files === 1 ? "file" : "files"}.`;
                        await list();
                    }
                } catch (error) {
                    status.textContent = errorMessage(error, "Could not back up the shared documents.") +
                        (deleting ? " The app was not deleted." : "");
                } finally {
                    busy = false;
                    backup.disabled = cancel.disabled = false;
                    restore.disabled = !shared || !select.options.length;
                    if (remove) remove.disabled = false;
                }
            });
            const restore = button("Restore Documents…", async () => {
                if (busy || !shared || !select.value ||
                    !window.confirm("Restore the selected backup? Existing files on the iPhone will be kept.")) return;
                busy = true;
                backup.disabled = restore.disabled = cancel.disabled = select.disabled = true;
                status.textContent = "Restoring shared documents…";
                try {
                    const result = await call("restore", select.value, 650000);
                    status.textContent = `${result.restored} restored · ${result.skipped} skipped because a file or folder already exists.`;
                } catch (error) {
                    status.textContent = errorMessage(error, "Could not restore the shared documents.");
                } finally {
                    busy = false;
                    backup.disabled = restore.disabled = cancel.disabled = select.disabled = false;
                }
            });
            const remove = deleting ? button("Delete Without Backing Up", () => {
                choice = "delete";
                dialog.close();
            }, "btn sr-app-delete") : null;
            backup.disabled = true;
            restore.disabled = true;
            if (deleting) dialog.append(title, element("p", "This uninstalls the app and deletes its local data. A documents backup includes only files the app shares."));
            else dialog.append(title, label);
            actions.append(cancel, backup, deleting ? remove : restore);
            dialog.append(status, actions);
            dialog.addEventListener("cancel", event => { if (busy) event.preventDefault(); });
            dialog.addEventListener("close", () => { dialog.remove(); resolve(choice); }, { once: true });
            document.body.append(dialog);
            dialog.showModal();
            void Promise.allSettled([deleting ? Promise.resolve() : list(), call("probe")]).then(([saved, access]) => {
                if (!dialog.open) return;
                shared = access.status === "fulfilled";
                backup.disabled = !shared;
                restore.disabled = !shared || !select.options.length;
                status.textContent = shared
                    ? (saved.status === "rejected" ? "Could not read saved backups." : "")
                    : errorMessage(access.reason, "Could not connect to Apple File Sharing.");
            });
        });
    }

    function commandesApp(app, manager, item, header, informations) {
        const { requete, suivreJob } = globalThis.tailscaleRelayJobs;
        const isInstalled = Boolean(app.installedAt);
        const pied = element("div", "", "sr-app-footer");
        const barre = element("div", "", "sr-app-controls");
        const status = element("p", "", "sr-app-action-status");
        status.setAttribute("role", "status");
        const controles = [];
        let renew;

        function afficherRetour() {
            const retour = manager.retours.get(app.id);
            const text = retour?.text || (app.activeJob ? "Operation in progress." : "");
            status.replaceChildren(text);
            if (retour?.activite || (!retour && app.activeJob)) {
                status.append(" ", lien("Open Activity", "/queue", "sr-app-activity-link"));
            }
            for (const controle of controles) controle.disabled = Boolean(app.activeJob) || manager.enCours.has(app.id);
            manager.actionsPrincipales.get(item)?.();
        }

        function informer(text, activite = false) {
            manager.retours.set(app.id, { text, activite });
            afficherRetour();
        }

        async function agir(travail, failure) {
            if (app.activeJob || manager.enCours.has(app.id)) return;
            manager.enCours.add(app.id);
            afficherRetour();
            try { await travail(); }
            catch { informer(failure); }
            finally {
                manager.enCours.delete(app.id);
                afficherRetour();
                manager.resume();
            }
        }

        if (isInstalled && app.canRefresh) {
            const auto = document.createElement("input");
            auto.type = "checkbox";
            auto.setAttribute("switch", "");
            auto.checked = Boolean(app.autoRefresh);
            const label = element("label", "", "sr-app-auto-refresh");
            label.append(auto, "Auto-Refresh");
            auto.addEventListener("change", event => {
                if (!event.isTrusted) return;
                const enabled = auto.checked;
                void agir(async () => {
                    informer("Saving…");
                    try {
                        await requete("set_refresh_enabled", { app_id: app.id, enabled: String(enabled) });
                        app.autoRefresh = enabled;
                        informer(enabled ? "Auto-Refresh enabled." : "Auto-Refresh disabled.");
                    } finally { auto.checked = Boolean(app.autoRefresh); }
                }, "Could not save Auto-Refresh. Try again.");
            });
            renew = () => agir(async () => {
                informer("Starting refresh…");
                try {
                    const job = await requete("refresh_app", { app_id: app.id });
                    if (typeof job !== "string" || !job) throw new Error("No refresh job");
                    informer("Refresh queued.", true);
                    const state = await suivreJob(job, () => item.isConnected, courant => {
                        informer(courant.status === "running" ? "Refreshing…" : "Refresh queued.", true);
                    });
                    if (!item.isConnected) return;
                    if (state?.status === "done") informer("Refreshed.");
                    else if (["cancelled", "canceled"].includes(state?.status)) informer("Refresh was cancelled.", true);
                    else if (state?.status === "failed") {
                        informer(globalThis.tailscaleRelayJobs.messageErreur(state.error, "Refresh failed."), true);
                    } else informer("Refresh is still in progress.", true);
                } catch { informer("Could not confirm the refresh.", true); }
                finally { manager.relire(); }
            }, "Could not start the refresh.");
            informations.append(label);
            controles.push(auto);
        } else if (isInstalled) {
            informations.append(element("p", app.account ? "No IPA saved for refresh." : "No Apple Account linked for refresh.", "sr-app-refresh-note"));
        }

        const documents = () => agir(() => documentDialog(app), "Could not open the documents controls.");
        const deleteItem = () => agir(async () => {
            const name = app.name || app.bundleID || "this app";
            if (isInstalled) {
                const choice = await documentDialog(app, true);
                if (!choice) return;
                const { apps } = await bridge.postMessage({ action: "appsCatalog" });
                const actuelle = apps.find(a => a.id === app.id);
                if (!item.isConnected) return;
                if (!actuelle?.installedAt || actuelle.activeJob) {
                    informer("The app’s status changed. Review it and try again.");
                    manager.relire();
                    return;
                }
                informer("Deleting app…");
                await requete("delete_app", { app_id: app.id }, AbortSignal.timeout(120000));
                manager.remove(app.id, item, choice === "backedUp" ? "Documents backed up. App deleted." : "App deleted.");
                return;
            }
            if (!window.confirm(`Remove the installation attempt for ${nom}? This also clears its history in TailscaleRelay.`)) return;
            informer("Removing attempt…");
            const { removed } = await bridge.postMessage({ action: "discardInstallAttempt", appID: app.id });
            if (removed) manager.remove(app.id, item, "Installation attempt removed.");
            else {
                informer("The app’s status changed. Review it and try again.");
                manager.relire();
            }
        }, isInstalled ? "Could not delete the app. Check that its device is reachable." : "Could not remove the attempt. Try again.");
        if (isInstalled) {
            const name = app.name || app.bundleID;
            let miseAJour, etatMiseAJour;
            const principale = button("Refresh Now", () => {
                if (app.activeJob || manager.enCours.has(app.id)) return;
                if (miseAJour || etatMiseAJour) {
                    return agir(() => manager.lancerMiseAJour(app, miseAJour), "Could not start the update.");
                }
                return renew?.();
            }, "btn btn-secondary sr-app-primary");
            const actualiserAction = () => {
                miseAJour = manager.miseAJour(app);
                etatMiseAJour = manager.etatMiseAJour(app, miseAJour);
                const afficheMiseAJour = Boolean(miseAJour || etatMiseAJour);
                principale.hidden = !afficheMiseAJour && !renew;
                principale.classList.toggle("btn-primary", afficheMiseAJour);
                principale.classList.toggle("btn-secondary", !afficheMiseAJour);
                if (afficheMiseAJour) manager.afficherMiseAJour(principale, app, miseAJour, etatMiseAJour);
                else {
                    delete principale.dataset.updateState;
                    if (principale.textContent !== "Refresh Now") principale.textContent = "Refresh Now";
                    principale.title = `Refresh ${nom} now`;
                    principale.setAttribute("aria-label", principale.title);
                    principale.disabled = Boolean(app.activeJob);
                }
                if (manager.enCours.has(app.id)) principale.disabled = true;
            };
            manager.actionsPrincipales.set(item, actualiserAction);
            actualiserAction();
            const more = button("⋯", async control => {
                if (control.dataset.menuOpen) return;
                control.dataset.menuOpen = "1";
                const rect = control.getBoundingClientRect();
                try {
                    const action = await bridge.postMessage({
                        action: "installedAppActions", x: String(rect.left), y: String(Math.min(rect.bottom, window.innerHeight)),
                        refresh: (miseAJour || etatMiseAJour) && renew ? "1" : "0",
                    });
                    if (!item.isConnected) return;
                    if (action === "refresh") await renew?.();
                    if (action === "versions") await manager.versions(app);
                    if (action === "profiles") globalThis.tailscaleRelayCatalogue.profiles(app, control);
                    if (action === "documents") await documents();
                    if (action === "delete") await deleteItem();
                } catch { informer("Could not open the app action."); }
                finally { delete control.dataset.menuOpen; }
            }, "sr-link sr-app-more");
            more.setAttribute("aria-label", `More actions for ${nom}`);
            more.setAttribute("aria-haspopup", "menu");
            more.title = "More Actions";
            controles.push(principale, more);
            barre.append(principale, more);
            header.append(barre);
        } else {
            const remove = button("Remove Attempt…", deleteItem, "sr-link sr-app-delete");
            controles.push(remove);
            barre.append(remove);
            pied.append(barre);
        }
        pied.append(status);
        afficherRetour();
        return pied;
    }

    function appRow(app, manager) {
        const item = element("article", "", "sr-app-item");
        const isInstalled = Boolean(app.installedAt);
        const compact = isInstalled;
        const name = app.name || app.bundleID || "Unnamed App";
        if (app.id) item.dataset.srAppId = app.id;
        item.dataset.srSortName = app.name || app.bundleID || "";
        const header = element("div", "", "sr-app-title");
        const identity = element("div", "", "sr-app-identity");
        const icon = element("span", "", "sr-library-icon");
        icon.setAttribute("aria-hidden", "true");
        icon.append(element("span"));
        const names = element("div", "", "sr-app-names");
        const title = element("div", "", "sr-app-name-line");
        const appName = element(compact ? "h3" : "h2", isInstalled ? "" : name);
        if (compact) {
            title.append(appName);
            names.append(title);
        } else names.append(appName);
        identity.append(icon, names);
        header.append(identity);
        if (app.icon) manager.afficherIcone(icon, app.icon);
        else if (app.installedAt && app.id) manager.chargerIcone(icon, app.id);
        const labels = element("div", "", "sr-app-tags");
        const fullVersion = globalThis.tailscaleRelayCatalogue.installedVersion(app);
        if (fullVersion && !compact) labels.append(element("span", `Version ${versionComplete}`, "muted"));
        const [state, statusClass] = appStatus(app);
        if (state !== "Installed") labels.append(element("span", state, `job-badge ${classeEtat}`));
        if (labels.hasChildNodes()) names.append(labels);
        if (!app.installedAt && app.bundleID) {
            names.append(element("p", app.bundleID, "muted sr-app-id"));
        }
        const details = element("dl", "", "sr-app-details");
        function add(list, name, value, className) {
            const pair = element("div", "", className);
            pair.append(element("dt", name));
            const definition = element("dd");
            definition.append(value instanceof Node ? value : document.createTextNode(value));
            pair.append(definition);
            list.append(pair);
        }
        let device = app.device || "Unknown device";
        if (/^[a-zA-Z0-9_-]{1,64}$/.test(app.deviceID || "")) {
            device = element("a", device);
            device.href = "/devices/" + app.deviceID;
        }
        item.append(header);
        if (compact) {
            const appareilLigne = element("p", "", "sr-app-device");
            appareilLigne.append(device);
            if (fullVersion) {
                const point = element("span", "·", "sr-app-meta-separator");
                point.setAttribute("aria-hidden", "true");
                const version = element("span", fullVersion, "sr-app-row-version");
                version.setAttribute("aria-label", `Version ${versionComplete}`);
                appareilLigne.append(point, version);
            }
            names.insertBefore(appareilLigne, labels.parentElement ? labels : null);
        } else {
            add(details, "Device", device, "sr-app-device-detail");
            item.append(details);
        }
        const account = element("span", app.account || "Not available", "sr-app-account-address");
        if (app.account) account.title = app.account;
        add(details, "Apple Account", account, "sr-app-account-detail");
        let informations;
        if (isInstalled) {
            const expiry = element("dl", "", "sr-app-row-expiration");
            const [labelText, value] = signingExpiry(app.profileExpiresAt);
            add(expiry, labelText, value);
            header.append(expiry);

            if (app.bundleID) add(details, "Bundle ID", app.bundleID);
            add(details, "Installed", dateApp(app.installedAt));
            add(details, "Last Refreshed", dateApp(app.refreshedAt));
            informations = element("div", "", "sr-app-disclosure");
            informations.id = `sr-app-details-${app.id}`;
            const detailsOuverts = manager.detailsOuverts;
            const afficherDetails = isOpen => {
                informations.hidden = !isOpen;
                bascule.setAttribute("aria-expanded", String(isOpen));
            };
            const bascule = button(name, () => {
                if (informations.hidden) detailsOuverts.add(app.id);
                else detailsOuverts.delete(app.id);
                afficherDetails(detailsOuverts.has(app.id));
            }, "sr-app-disclosure-toggle");
            bascule.setAttribute("aria-label", `${nom}, app details`);
            bascule.setAttribute("aria-controls", informations.id);
            appName.append(bascule);
            informations.append(details);
            afficherDetails(detailsOuverts.has(app.id));
            item.append(informations);
        }
        if (app.signingRepair) {
            const conseil = app.canRefresh
                ? "TailscaleRelay will retry with the saved IPA when the device is reachable."
                : "Import the original IPA to re-sign this app.";
            item.append(element("p", conseil, "sr-app-issue"));
        }
        const { typeErreur, messageErreur } = globalThis.tailscaleRelayJobs;
        if (app.latestError) {
            const defaut = app.latestJobKind === "install" ? "Installation failed."
                : app.latestJobKind === "re-sign" ? "Re-signing failed." : "Refresh failed.";
            const raison = messageErreur(app.latestError, defaut);
            const notice = element("p", raison, "sr-app-issue");
            item.append(notice);
            if (typeErreur(app.latestError) === "certificate-limit") {
                item.append(button("Review Certificates…", () => examinerCertificats(app.latestJobID),
                    "btn btn-sm btn-secondary sr-app-install-log"));
            }
            item.append(button("View Operation Log…", async () => {
                try { await bridge.postMessage({ action: "installLogs", jobID: app.latestJobID }); }
                catch { notice.textContent = raison + " Could not open the operation log."; }
            }, "btn btn-sm btn-secondary sr-app-install-log"));
        }
        if (app.id) item.append(commandesApp(app, manager, item, header, informations));
        return item;
    }

    const compareNames = (a, b) => a.localeCompare(b, undefined, { sensitivity: "base" });

    function renderCatalog(content, apps, guests, manager) {
        const installed = apps.filter(app => app.installedAt);
        installed.sort((a, b) => compareNames(a.name || a.bundleID || "", b.name || b.bundleID || ""));

        if (!apps.length && !installed.length) {
            content.replaceChildren(element("p", "No apps installed with TailscaleRelay yet.", "muted sr-app-empty"));
            return;
        }
        const attempts = apps.filter(app => !app.installedAt);
        const sections = [];
        for (const [title, list] of [["Installed Apps", installed], ["Installation Attempts", attempts]]) {
            if (!list.length) continue;
            const section = element("section", "", "sr-app-group");
            if (list === installed) section.dataset.srInstalledList = "";
            section.append(element("h2", title, "sr-app-group-title"));
            if (list === installed) {
                const colonnes = element("div", "", "sr-installed-columns");
                colonnes.setAttribute("aria-hidden", "true");
                colonnes.append(element("span", "App"), element("span", "Signature Expires"));
                section.append(colonnes);
            }
            section.append(...list.map(app => appRow(app, manager)));
            sections.push(section);
        }
        content.replaceChildren(...sections);
    }

    function catalogue(main) {
        const panel = element("section", "", "sr-app-catalog");
        const header = element("div", "", "page-header sr-app-catalog-header");
        const title = element("h1", "Apps");
        header.append(title);
        const content = element("div", "", "sr-app-content");
        content.setAttribute("aria-live", "polite");
        const status = element("p", "", "sr-app-action-status");
        status.setAttribute("role", "status");
        panel.append(header);
        const installedList = element("div");
        globalThis.tailscaleRelayAppInstaller(installedList, load,
            (paquets, lot) => library.reviewBatch(paquets, lot));
        const guestStatus = element("p", "", "sr-app-action-status sr-app-library-note");
        guestStatus.setAttribute("role", "status");
        const inbox = element("section", "", "sr-app-group sr-app-inbox");
        inbox.hidden = true;
        installedList.append(status, guestStatus, inbox, content);
        const vues = element("div");
        vues.append(installedList);
        panel.append(vues);
        let refreshing = false;
        let latestApps = [];
        let guests = [];
        const library = globalThis.tailscaleRelayCatalogue.mount(vues, installedList, inbox, load,
            () => !refreshing, () => {
                for (const row of content.querySelectorAll("[data-sr-installed-list] > .sr-app-item")) {
                    manager.actionsPrincipales.get(row)?.();
                }
            }, () => latestApps.filter(app => app.installedAt), header);
        let lecture = 0;
        let aRelire = false;
        let catalogueCharge = false;
        const chargerIcones = new IntersectionObserver(entries => {
            for (const { target, isIntersecting } of entries) {
                if (!isIntersecting) continue;
                chargerIcones.unobserve(target);
                void bridge.postMessage({ action: "installedAppIcon", appID: target.dataset.srIconApp })
                    .then(({ png }) => manager.afficherIcone(target, png)).catch(() => {});
            }
        });
        const manager = {
            versions: app => library.versions(app),
            miseAJour: library.updateFor,
            lancerMiseAJour: library.updateInstalled,
            etatMiseAJour: library.updateState,
            afficherMiseAJour: library.updateAppearance,
            actionsPrincipales: new WeakMap(),
            enCours: new Set(),
            retours: new Map(),
            detailsOuverts: new Set(),
            afficherIcone(target, png) {
                if (!png) return;
                const image = element("img");
                image.alt = "";
                image.addEventListener("load", () => target.replaceChildren(image), { once: true });
                image.src = `data:image/png;base64,${png}`;
            },
            chargerIcone(target, id) {
                target.dataset.srIconApp = id;
                chargerIcones.observe(target);
            },
            relire() { aRelire = true; },
            resume() { if (aRelire && !manager.enCours.size) void load(); },
            remove(id, card, text) {
                manager.retours.delete(id);
                manager.detailsOuverts.delete(id);
                status.textContent = text;
                // Keep the other cards mounted while their commands are running.
                const groupe = card.parentElement;
                card.remove();
                if (!groupe?.querySelector(".sr-app-item")) groupe?.remove();
                manager.relire();
            },
        };
        async function load() {
            if (!panel.isConnected) return;
            if (manager.enCours.size) { manager.relire(); return; }
            aRelire = false;
            const request = ++lecture;
            refreshing = true;
            if (!content.hasChildNodes()) content.replaceChildren(element("p", "Loading…", "muted"));
            try {
                const data = await bridge.postMessage({ action: "appsCatalog" });
                if (!panel.isConnected || request !== lecture) return;
                if (manager.enCours.size) { manager.relire(); return; }
                rendre(data.apps);
                void loadGuests(request, data.apps);
                void library.refresh();
                catalogueCharge = true;
                if (status.textContent === "Could not load the list of apps.") status.textContent = "";
            } catch {
                if (panel.isConnected && request === lecture) {
                    status.textContent = "Could not load the list of apps.";
                    if (!catalogueCharge) content.replaceChildren();
                }
            } finally { if (request === lecture) refreshing = false; }
        }
        function rendre(apps) {
            latestApps = apps;
            library.renderInbox();
            const focus = document.activeElement;
            const id = focus?.closest("[data-sr-app-id]")?.dataset.srAppId;
            const label = focus?.textContent;
            const tag = focus?.tagName;
            chargerIcones.disconnect();
            renderCatalog(content, apps, guests, manager);
            if (id) {
                const card = content.querySelector(`[data-sr-app-id="${CSS.escape(id)}"]`);
                const name = focus.getAttribute("aria-label");
                [...(card?.querySelectorAll("button, input, a, summary") || [])]
                    .find(control => control.tagName === tag && control.textContent === label &&
                        control.getAttribute("aria-label") === name)?.focus({ preventScroll: true });
            }
        }
        async function loadGuests() {}
        main.append(panel);
        library.watchInbox();
        globalThis.tailscaleRelayAppsChanged = load;
        void load();
    }

    function lien(text, address, className = "btn btn-secondary") {
        const a = element("a", text, className);
        a.href = address;
        return a;
    }

    function button(text, action, className = "btn btn-secondary") {
        const b = element("button", text, className);
        b.type = "button";
        b.addEventListener("click", e => { if (e.isTrusted) void action(b); });
        return b;
    }

    function commande(text, action) {
        return button(text, () => bridge.postMessage({ action }).catch(() => {}));
    }

    function deviceID(value) {
        return String(value || "").replace(/[^a-z0-9]/gi, "").toLowerCase();
    }

    function deviceName(value) {
        return String(value || "").normalize("NFKD").replace(/\p{Mark}/gu, "")
            .toLowerCase().replace(/[^\p{Letter}\p{Number}]/gu, "");
    }

    function devicesToPair(source, devices, enregistres) {
        const wifi = source === "wifi";
        return devices.filter(device => {
            if (source === "usb") {
                const id = deviceID(device.id);
                return !id || !enregistres.some(d => deviceID(d.udid) === id);
            }
            if (device.address && enregistres.some(d => [d.ip, d.mdns_ip].includes(device.address))) return false;
            if (!wifi) return true;
            // Bonjour and the registered name can differ in spacing, accents or apostrophes.
            // An ambiguous or generic name stays visible for pairing.
            const name = deviceName(device.name);
            if (!name || /^(?:iphone|ipad)(?:[0-9]+)?(?:air|mini|pro|max|promax|plus)?(?:[0-9]+)?$/.test(name)) return true;
            return enregistres.filter(d => deviceName(d.name) === name).length !== 1
                || devices.filter(d => deviceName(d.name) === name).length !== 1;
        });
    }

    function ajouterIPhone(main) {
        const field = main.querySelector('input[name="pairing_blob_b64"]');
        const form = field?.form;
        const card = field?.closest(".card");
        if (!form || !card || card.classList.contains("sr-device-add")) return;
        const page = card.parentElement;
        const ip = form.querySelector('input[name="ip"]');
        const file = form.querySelector('input[type="file"]');
        const valider = form.querySelector('button[type="submit"]');
        if (!ip || !file || !valider) return;

        card.classList.add("sr-device-add");
        const boite = element("dialog", "", "sr-pair-dialog sr-pair-import");
        const titreFormulaire = card.querySelector("h2");
        titreFormulaire.textContent = "Import Pairing File";
        titreFormulaire.id = "sr-pair-import-title";
        titreFormulaire.tabIndex = -1;
        boite.setAttribute("aria-labelledby", titreFormulaire.id);
        const conseil = element("p", "Select your iPhone, then choose its pairing file.", "sr-pair-intro");
        const feedback = element("p", "", "sr-feedback");
        feedback.setAttribute("role", "status");
        const close = button("Cancel", () => boite.close());
        const help = element("details", "", "sr-pairing-details");
        const open = button("Open Pairing Tool…", async b => {
            b.disabled = true;
            feedback.textContent = "";
            try { await bridge.postMessage({ action: "openPairingTool" }); }
            catch { feedback.textContent = "Could not open the pairing tool. Try again or open idevice_pair.dmg from the TailscaleRelay folder."; }
            finally { b.disabled = false; }
        });
        help.append(element("summary", "Recover a pairing from the old tool"),
            element("p", "If the external tool is still open with a paired device, select it and click Save to file… Then choose that file here."), open);
        const actionsFormulaire = element("div", "", "sr-pair-actions");
        actionsFormulaire.append(close, valider);
        const adressesTrouvees = element("label", "iPhone connection", "form-field sr-device-addresses");
        const choixAdresse = document.createElement("select");
        choixAdresse.required = true;
        const aideAdresse = element("small");
        aideAdresse.id = "sr-pair-import-address-help";
        aideAdresse.setAttribute("role", "status");
        choixAdresse.setAttribute("aria-describedby", aideAdresse.id);
        const rescanner = button("Scan Again", rechercher, "sr-link");
        const aideReseau = element("div", "", "sr-device-address-help");
        aideReseau.append(aideAdresse, rescanner);
        const etiquetteIP = ip.closest("label");
        etiquetteIP.classList.add("sr-device-ip");
        const adresseManuelle = "manual";
        let saisieManuelle = false;
        adressesTrouvees.append(choixAdresse);
        choixAdresse.addEventListener("change", () => {
            saisieManuelle = choixAdresse.value === adresseManuelle;
            address(saisieManuelle ? "" : choixAdresse.value);
            etiquetteIP.hidden = !saisieManuelle;
            aideReseau.hidden = saisieManuelle || !aideAdresse.textContent;
            if (saisieManuelle) ip.focus();
        });
        form.before(conseil);
        form.prepend(adressesTrouvees, aideReseau);
        form.append(help, feedback, actionsFormulaire);
        const labelText = [...valider.childNodes].find(n => n.nodeType === Node.TEXT_NODE && /register/i.test(n.textContent));
        if (labelText) labelText.textContent = "Add Device";
        const etiquetteFichier = [...file.parentNode.childNodes].find(n => n.nodeType === Node.TEXT_NODE && /pairing/i.test(n.textContent));
        if (etiquetteFichier) etiquetteFichier.textContent = "Pairing file (.plist)";
        ip.placeholder = "iPhone’s IPv4 address";
        const list = element("section", "", "sr-device-discovery");
        const header = element("div", "", "sr-section-header");
        const titreDecouverte = element("h2", "Available Devices");
        header.append(titreDecouverte);
        const actions = element("div", "", "sr-actions");
        const refresh = button("Scan Again", rechercher);
        let dernierBouton;
        const manuel = button("Import Pairing File…", afficherImport, "sr-link");
        manuel.setAttribute("aria-haspopup", "dialog");
        const wireless = button("Pair over Wi-Fi…", b => openPairing(b, "wifi"), "btn btn-primary");
        actions.append(wireless, refresh);
        header.append(actions);
        const resultatRecherche = element("p", "", "sr-device-empty sr-device-scan-status");
        resultatRecherche.setAttribute("role", "status");
        list.append(header, resultatRecherche);
        const groupes = {};
        for (const [key, title] of [["usb", "USB"], ["wifi", "Local Network · Bonjour"], ["tailscale", "Tailscale"]]) {
            const section = element("section", "", "sr-device-group");
            const rows = element("div", "", "sr-device-rows");
            rows.setAttribute("aria-live", "polite");
            section.append(element("h3", title), rows);
            list.append(section);
            groupes[key] = rows;
        }

        const avance = element("details", "", "sr-device-advanced");
        avance.append(element("summary", "Advanced"), manuel);
        list.append(avance);
        const enregistres = [...page.querySelectorAll(":scope > .card")].find(s => s !== card);
        if (enregistres) {
            enregistres.classList.add("sr-device-registered");
            const h2 = enregistres.querySelector("h2");
            if (h2) h2.textContent = "My Devices";
            if (document.querySelector('.sr-setup[data-sr-setup-ready="true"]')
                && document.documentElement.dataset.srView === "setup-0") {
                const add = element("details", "", "sr-setup-details sr-setup-add-device");
                add.append(element("summary", "Pair another iPhone"), list);
                enregistres.after(add);
            } else enregistres.after(list);
        } else {
            card.before(list);
        }
        card.before(boite);
        boite.append(card);
        boite.addEventListener("close", () => {
            if (dernierBouton?.isConnected) dernierBouton.focus({ preventScroll: true });
            dernierBouton = undefined;
        });

        function address(value) {
            if (ip.value === value) return;
            ip.value = value;
            ip.dispatchEvent(new Event("input", { bubbles: true }));
            ip.dispatchEvent(new Event("change", { bubbles: true }));
        }

        function afficherImport(b) {
            if (document.querySelector("dialog[open]")) return;
            dernierBouton = b;
            feedback.textContent = "";
            proposerAdresses();
            help.open = false;
            boite.showModal();
            titreFormulaire.focus({ preventScroll: true });
        }

        const noneText = {
            usb: "No iPhone or iPad connected. Plug it in, unlock it and tap Trust if asked.",
            wifi: "No devices found. Keep the iPhone unlocked on the same network, then scan again.",
            tailscale: "No iPhone or iPad found. Connect the iPhone to the same Tailscale account as this server.",
        };
        const indisponible = {
            usb: "USB detection failed. Try scanning again.",
            wifi: "Local network discovery is unavailable. Try scanning again.",
            tailscale: "Could not read Tailscale. Check that it’s connected on this server, or add the address manually.",
        };
        const inventaireReseau = {};
        let appareilsConnus = [];
        let inventaireDisponible = false;
        let rechercheEnCours;
        let relancerRecherche = false;
        const setup = () => document.documentElement.dataset.srView === "setup-0";
        function adressesDisponibles() {
            const sources = document.documentElement.dataset.srConnection === "tailscale"
                ? ["tailscale", "wifi"] : ["wifi", "tailscale"];
            return sources.flatMap(source => (inventaireReseau[source] || [])
                .filter(a => source !== "tailscale" || a.online)
                .map(a => ({ ...a, source })));
        }

        async function openPairing(b, mode, device, chosenIP) {
            if (rechercheEnCours) {
                const text = b.textContent;
                b.disabled = true;
                b.textContent = "Finding iPhone addresses…";
                try { await rechercheEnCours; }
                finally {
                    b.disabled = false;
                    b.textContent = b === wireless && appareilsConnus.length ? "Pair Another iPhone…" : text;
                }
            }
            if (!inventaireDisponible || !list.isConnected) return;
            const connection = document.documentElement.dataset.srConnection;
            return globalThis.tailscaleRelayPair({ mode, device, addresses: adressesDisponibles(), address: chosenIP, connection });
        }

        function proposerAdresses() {
            const addresses = adressesDisponibles();
            const connection = document.documentElement.dataset.srConnection;
            const sourcePreferee = connection === "tailscale" ? "tailscale" : "wifi";
            const preferees = addresses.filter(a => a.source === sourcePreferee);
            const options = addresses.map(device => {
                const mode = device.source === "wifi" ? "Local network" : "Tailscale";
                const option = element("option", `${appareil.name} · ${mode} · ${appareil.address}`);
                option.value = device.address;
                return option;
            });
            const invitation = element("option", "Select your iPhone…");
            invitation.value = "";
            const manuel = element("option", "Enter an IP address manually…");
            manuel.value = adresseManuelle;
            choixAdresse.replaceChildren(invitation, ...options, manuel);
            if (!saisieManuelle && !ip.value && preferees.length === 1) address(preferees[0].address);
            choixAdresse.value = saisieManuelle ? adresseManuelle : options.some(option => option.value === ip.value) ? ip.value : "";
            if (!saisieManuelle && choixAdresse.value === "" && ip.value) address("");
            etiquetteIP.hidden = !saisieManuelle;
            rescanner.disabled = Boolean(rechercheEnCours);
            aideAdresse.textContent = preferees.length ? "" : rechercheEnCours ? "Finding iPhone addresses…"
                : connection === "tailscale" ? "Connect Tailscale on your iPhone, then scan again."
                : "Keep your iPhone on the same network, then scan again.";
            aideReseau.hidden = saisieManuelle || !aideAdresse.textContent;
        }

        function show(key, result) {
            const target = groupes[key];
            const listeAppareils = devicesToPair(key, result.devices || [], appareilsConnus);
            inventaireReseau[key] = listeAppareils;
            target.parentElement.hidden = (setup() || appareilsConnus.length > 0) && !listeAppareils.length && result.status === "ready";
            if (!listeAppareils.length) {
                const message = result.status === "permission"
                    ? "Allow TailscaleRelay in System Settings → Privacy & Security → Local Network, then scan again."
                    : result.status === "ready" ? noneText[key] : indisponible[key];
                target.replaceChildren(element("p", message, "sr-device-empty"));
                return;
            }
            const rows = listeAppareils.map(device => {
                const row = element("div", "", "sr-device-row");
                const details = element("div", "", "sr-device-identity");
                const state = key === "usb" ? "Connected by USB" : key === "tailscale"
                    ? device.online ? "Online" : "Offline"
                    : device.remotePairing ? "Remote pairing available" : "Visible on the local network";
                const detail = device.address ? `${etat} · ${appareil.address}` : state;
                details.append(element("strong", device.name), element("small", detail));
                const text = key === "usb" ? "Pair via USB…" : "Pair…";
                const action = button(text, b => {
                    if (key === "usb") return openPairing(b, "usb", device);
                    if (key === "wifi") return openPairing(b, "wifi", device, device.address);
                    const cable = inventaireReseau.usb || [];
                    if (cable.length === 1) return openPairing(b, "usb", cable[0], device.address);
                    return openPairing(b, "wifi", device, device.address);
                });
                if (setup() && (key === "usb" || (key === "wifi" && device.remotePairing) || (key === "tailscale" && device.online))) {
                    action.dataset.srSetupPair = "";
                }
                action.setAttribute("aria-label", `${texte} · ${appareil.name}`);
                row.append(details, action);
                return row;
            });
            target.replaceChildren(...rows);
        }

        function rechercher() {
            if (!list.isConnected) return;
            if (rechercheEnCours) return rechercheEnCours;
            refresh.disabled = true;
            resultatRecherche.textContent = "Looking for devices…";
            for (const target of Object.values(groupes)) target.parentElement.hidden = true;
            const error = { status: "unavailable", devices: [] };
            rechercheEnCours = Promise.allSettled([
                bridge.postMessage({ action: "deviceInventory" }),
                bridge.postMessage({ action: "nearbyDevices" }),
            ]).then(([inventaire, bonjour]) => {
                if (!list.isConnected) return;
                inventaireDisponible = inventaire.status === "fulfilled" && Array.isArray(inventaire.value.registered);
                if (!inventaireDisponible) {
                    resultatRecherche.textContent = "Could not check which devices are already paired. Click Scan Again to retry.";
                    for (const key of Object.keys(inventaireReseau)) delete inventaireReseau[key];
                    return;
                }
                appareilsConnus = inventaire.value.registered;
                const resultats = {
                    usb: inventaire.value.usb || error,
                    wifi: bonjour.status === "fulfilled" ? bonjour.value : error,
                    tailscale: inventaire.value.tailscale || error,
                };
                for (const [key, result] of Object.entries(resultats)) show(key, result);
                const nouveaux = Object.values(inventaireReseau).some(devices => devices.length > 0);
                const complet = Object.values(resultats).every(result => result.status === "ready");
                if (setup()) {
                    const pair = appareilsConnus.length ? null : list.querySelector("[data-sr-setup-pair]");
                    if (pair) pair.className = "btn btn-primary";
                    wireless.className = pair || appareilsConnus.length ? "btn btn-secondary" : "btn btn-primary";
                    resultatRecherche.textContent = !appareilsConnus.length && !nouveaux && complet
                        ? "No iPhone found. Keep it unlocked and scan again." : "";
                } else {
                    wireless.className = "btn btn-primary";
                    resultatRecherche.textContent = appareilsConnus.length && !nouveaux && complet ? "No new devices found." : "";
                }
            }).finally(() => {
                rechercheEnCours = null;
                if (!list.isConnected) return;
                proposerAdresses();
                titreDecouverte.textContent = appareilsConnus.length ? "Add a Device" : "Available Devices";
                wireless.textContent = appareilsConnus.length ? "Pair Another iPhone…" : "Pair over Wi-Fi…";
                wireless.disabled = !inventaireDisponible;
                refresh.disabled = false;
                if (relancerRecherche) {
                    relancerRecherche = false;
                    void rechercher();
                }
            });
            proposerAdresses();
            return rechercheEnCours;
        }
        if (enregistres) {
            const miseAJour = new MutationObserver(() => {
                if (!list.isConnected) { miseAJour.disconnect(); return; }
                if (rechercheEnCours) relancerRecherche = true;
                else void rechercher();
            });
            miseAJour.observe(enregistres, { childList: true, subtree: true, characterData: true });
        }
        void rechercher();
        if (setup()) {
            let signatureUSB;
            async function surveillerCable() {
                if (!list.isConnected || !setup()) return;
                if (!rechercheEnCours && !document.querySelector("dialog[open]")) {
                    try {
                        const signature = JSON.stringify(await bridge.postMessage({ action: "setupUSB" }));
                        if (signature !== signatureUSB) {
                            signatureUSB = signature;
                            void rechercher();
                        }
                    } catch { /* The manual scan still works when polling is unavailable. */ }
                }
                setTimeout(surveillerCable, 2500);
            }
            setTimeout(surveillerCable, 2500);
        }
    }

    function deviceList(main) {
        const table = main.querySelector(".sr-device-registered .table");
        if (!table) return;
        table.classList.add("sr-device-list-table");
        for (const row of table.tBodies[0]?.rows || []) {
            const name = row.cells[0];
            const actions = row.cells[row.cells.length - 1];
            const manage = actions?.querySelector('a[href^="/devices/"]');
            if (name && manage) {
                manage.className = "sr-device-list-link";
                manage.replaceChildren(...name.childNodes);
                name.append(manage);
                row.classList.add("sr-device-link-row");
            }
            const original = actions?.querySelector("form button.btn-danger");
            if (!original || actions.querySelector(".sr-device-list-more")) continue;
            const more = button("More", async control => {
                if (control.dataset.menuOpen || original.disabled) return;
                control.dataset.menuOpen = "1";
                const rect = control.getBoundingClientRect();
                try {
                    const action = await bridge.postMessage({
                        action: "deviceListActions", x: String(rect.left), y: String(rect.bottom),
                    });
                    if (action === "remove" && original.isConnected && !original.disabled) original.click();
                } catch {}
                finally { delete control.dataset.menuOpen; }
            }, "btn btn-secondary sr-toolbar-menu sr-device-list-more");
            more.setAttribute("aria-label", `More actions for ${name.textContent.trim()}`);
            more.setAttribute("aria-haspopup", "menu");
            original.closest("form").hidden = true;
            actions.append(more);
        }
        presenterAppareils(table, [...table.querySelectorAll(".sr-device-list-link")]);
    }

    const appareilsPresentes = new WeakSet();
    let overviewRefresh;

    function overviewRefreshState(grid) {
        if (!grid || overviewRefresh?.grid === grid) return;
        clearTimeout(overviewRefresh?.timer);
        for (const old of grid.querySelectorAll(".sr-overview-refresh, .sr-overview-refresh-toggle, .sr-overview-refresh-warning")) old.remove();
        const state = { grid };
        overviewRefresh = state;
        const jobs = globalThis.tailscaleRelayJobs;
        const format = seconds => new Date(seconds * 1000).toLocaleString(undefined, {
            dateStyle: "medium", timeStyle: "short",
        });
        const rows = [];
        for (const link of grid.querySelectorAll(".sr-overview-device-link")) {
            const card = link.closest(".sr-overview-device-card");
            const count = card.querySelector(".device-summary > .summary-count");
            if (!count) continue;
            const id = link.pathname.split("/")[2];
            const panel = element("div", "", "sr-overview-refresh");
            panel.id = `sr-overview-refresh-${id}`;
            panel.setAttribute("popover", "auto");
            panel.setAttribute("role", "group");
            panel.setAttribute("aria-label", "Auto-Refresh Details");
            const toggle = element("button", "Auto-Refresh…", "sr-app-disclosure-toggle sr-overview-refresh-toggle");
            toggle.type = "button";
            toggle.setAttribute("popovertarget", panel.id);
            panel.addEventListener("beforetoggle", event => {
                if (event.newState !== "open") return;
                const anchor = toggle.getBoundingClientRect();
                const above = innerHeight - anchor.bottom < 180 && anchor.top > innerHeight / 2;
                panel.toggleAttribute("data-above", above);
                panel.style.setProperty("--refresh-anchor-right", `${anchor.right}px`);
                panel.style.setProperty("--refresh-anchor-y", `${above ? anchor.top - 6 : anchor.bottom + 6}px`);
            });
            const warning = element("p", "", "sr-overview-refresh-warning");
            const dates = element("dl");
            const last = element("dd");
            const next = element("dd");
            for (const [label, value] of [["Last Refresh", last], ["Next Expiry", next]]) {
                const row = element("div");
                row.append(element("dt", label), value);
                dates.append(row);
            }
            const connection = element("p", "", "muted");
            const check = button("Check Connection", async button => {
                button.disabled = true;
                button.textContent = "Checking…";
                connection.textContent = "";
                try {
                    const result = await jobs.requete("probe_device", { device_id: id }, AbortSignal.timeout(15000));
                    if (result.reachable_ms == null) connection.textContent = advice(card.hasAttribute("data-sr-tv"));
                } catch {
                    connection.textContent = advice(card.hasAttribute("data-sr-tv"));
                } finally {
                    button.textContent = "Check Connection";
                    button.disabled = false;
                }
            });
            connection.setAttribute("role", "status");
            panel.append(dates, check, connection);
            count.after(toggle);
            count.parentElement.append(warning, panel);
            rows.push({ id, card, toggle, dates, last, next, warning });
        }
        function advice() {
            return "Reconnect the iPhone to Wi-Fi with Tailscale active, or connect it by USB.";
        }
        function set(control, value) {
            if (control.textContent !== value) control.textContent = value;
        }
        async function read() {
            if (overviewRefresh !== state || !grid.isConnected) return;
            try {
                const apps = await globalThis.tailscaleRelayCatalogue.installedApps();
                if (overviewRefresh !== state || !grid.isConnected) return;
                for (const { id, card, toggle, dates, last, next: expiry, warning: notice } of rows) {
                    const installed = apps.filter(app => app.deviceID === id && app.installedAt);
                    const enabled = installed.filter(app => app.autoRefresh);
                    const failures = enabled.filter(app => app.latestJobKind === "refresh" && app.latestError);
                    const next = enabled.filter(app => app.profileExpiresAt).sort((a, b) => a.profileExpiresAt - b.profileExpiresAt)[0];
                    const refreshed = Math.max(0, ...enabled.map(app => app.refreshedAt || 0));
                    const repair = enabled.find(app => app.signingRepair);
                    const missing = enabled.find(app => !app.accountID || app.ipaPresent === false);
                    const pairing = failures.some(app => jobs.typeErreur(app.latestError) === "pairing-unreachable");
                    const expired = next && next.profileExpiresAt * 1000 <= Date.now();
                    const failure = failures[0]?.latestError;
                    const warning = repair ? `Re-sign ${repair.name} in Apps.`
                        : missing && !missing.accountID ? "Reconnect the Apple Account."
                        : missing ? `Import the IPA for ${missing.name} again.`
                        : pairing ? advice()
                        : failure ? jobs.messageErreur(failure, "Last refresh failed. Open Activity for details.")
                        : expired ? `${next.name} has expired. Use Refresh All.` : "";
                    const status = warning ? "Issue" : enabled.some(app => app.activeJob === "refresh") ? "Running…"
                        : !enabled.length ? "Off" : enabled.length === installed.length ? "On" : `${enabled.length}/${installed.length}`;
                    set(toggle, `Auto-Refresh ${status}`);
                    toggle.hidden = !installed.length;
                    set(notice, warning);
                    dates.hidden = !enabled.length;
                    set(last, refreshed ? format(refreshed) : "None yet");
                    set(expiry, next ? `${next.name} · ${format(next.profileExpiresAt)}` : "Unknown");
                }
            } catch {
                if (grid.isConnected && overviewRefresh === state) {
                    for (const { toggle, dates, warning } of rows) {
                        toggle.hidden = false;
                        set(toggle, "Auto-Refresh Unavailable");
                        set(warning, "");
                        dates.hidden = true;
                    }
                }
            }
            if (overviewRefresh === state && grid.isConnected) state.timer = setTimeout(read, 30000);
        }
        void read();
    }

    function presenterAppareils(conteneur, liens) {
        if (!conteneur || appareilsPresentes.has(conteneur) || !liens.length) return;
        appareilsPresentes.add(conteneur);
    }

    let seenRoute;
    let deviceDetails;

    function devicePage(main, path) {
        main.classList.add("sr-device-detail");
        const apps = main.querySelector('form[action^="/api/reconcile_apps"]')?.closest(".card");
        apps?.classList.add("sr-device-apps");
        const installRow = main.querySelector(".device-mgmt-row");
        const options = installRow?.closest(".card");
        if (options && !options.classList.contains("sr-device-options-card")) {
            const title = options.querySelector(":scope > h2");
            const control = button("Device Options", button => {
                const expanded = button.getAttribute("aria-expanded") === "true";
                button.setAttribute("aria-expanded", String(!expanded));
            }, "sr-device-options-disclosure");
            control.setAttribute("aria-expanded", "false");
            title?.replaceChildren(control);
            options.classList.add("sr-device-options-card");
            installRow.classList.add("sr-device-install-row");
        }

        const info = main.querySelector(".info-table");
        for (const row of info?.rows || []) {
            const [label, value] = row.cells;
            if (label.textContent === "Discovery") {
                label.textContent = "Address Source";
                if (value.textContent === "static") value.textContent = "Manual";
            }
        }
    }

    async function examinerCertificats(jobID) {
        if (!jobID || document.querySelector(".sr-certificate-review")) return;
        const dialog = element("dialog", "", "sr-certificate-review");
        const title = element("h2", "Replace an Apple Development Certificate");
        title.id = "sr-certificate-title";
        dialog.setAttribute("aria-labelledby", title.id);
        const content = element("div");
        const status = element("p", "Reading certificates from Apple…");
        status.setAttribute("role", "status");
        const actions = element("div", "", "sr-actions");
        const close = button("Cancel", () => dialog.close());
        actions.append(close);
        dialog.append(title, content, status, actions);
        document.body.append(dialog);
        dialog.addEventListener("close", () => dialog.remove(), { once: true });
        dialog.showModal();
        const lireErreur = error => {
            try {
                const data = JSON.parse(error.message || "");
                return data.ServerError || data.error || error.message;
            } catch { return error.message; }
        };
        try {
            const plan = await globalThis.tailscaleRelayJobs.requete("review_certificate", { job_id: jobID }, AbortSignal.timeout(40000));
            if (!dialog.open) return;
            const selecteur = element("select");
            const label = element("label", "Certificate to replace");
            label.htmlFor = selecteur.id = "sr-certificate-choice";
            selecteur.append(new Option("Choose a certificate", ""));
            for (const certificate of plan.certificates) {
                selecteur.append(new Option(certificate.label, certificate.serial));
            }
            const impact = element("div");
            const notice = "Apps installed outside TailscaleRelay may also stop opening.";
            let enCours = false;
            let terminee = false;
            const remplacer = button("Revoke and Replace…", async () => {
                const certificate = plan.certificates.find(input => input.serial === selecteur.value);
                if (!certificate || enCours) return;
                enCours = true;
                selecteur.disabled = remplacer.disabled = close.disabled = true;
                status.textContent = "";
                try {
                    const rows = certificate.apps.map(app => labelText(app));
                    const result = await bridge.postMessage({
                        action: "replaceCertificate", token: plan.token, serial: certificate.serial,
                        certificate: certificate.label, impact: rows.join("\n"),
                    });
                    if (result.error) throw new Error(result.error);
                    if (result.cancelled) return;
                    terminee = true;
                    const reprise = result.queued_repairs
                        ? ` Re-signing queued for ${resultat.queued_repairs} app(s).` : "";
                    const essai = result.retry_job ? " The original operation will retry." : "";
                    status.textContent = (result.revoked
                        ? "The certificate was replaced."
                        : "A usable certificate is now available.") + reprise + essai;
                    status.append(" ", lien("Open Activity", "/queue", "sr-app-activity-link"));
                } catch (error) {
                    terminee = true;
                    status.textContent = globalThis.tailscaleRelayJobs.messageErreur(lireErreur(error), lireErreur(error))
                        || "Could not confirm the result. Check Activity before trying again.";
                } finally {
                    enCours = false;
                    close.disabled = false;
                    if (terminee) close.textContent = "Close";
                    else selecteur.disabled = remplacer.disabled = false;
                }
            }, "btn btn-danger");
            remplacer.disabled = true;
            dialog.addEventListener("cancel", event => { if (enCours) event.preventDefault(); });
            const labelText = app => `${app.name} on ${app.device} (${app.certain ? "will stop opening" : "may stop opening"}${app.can_repair ? "" : ", IPA needed"})`;
            selecteur.addEventListener("change", () => {
                const certificate = plan.certificates.find(input => input.serial === selecteur.value);
                remplacer.disabled = !certificate;
                impact.replaceChildren();
                if (!certificate) return;
                if (certificate.apps.length) {
                    const list = element("ul");
                    list.append(...certificate.apps.map(app => element("li", labelText(app))));
                    impact.append(list);
                } else impact.append(element("p", "No TailscaleRelay app is linked to this certificate."));
                impact.append(element("p", notice, "muted"));
            });
            status.textContent = "";
            content.append(label, selecteur, impact);
            actions.append(remplacer);
        } catch (error) {
            close.textContent = "Close";
            status.textContent = lireErreur(error) || "Could not read the certificates. Try again.";
        }
    }

    function tableauActivite(jobs, load, feedback) {
        if (!jobs.length) return element("p", "No activity yet.", "muted");
        const table = element("table", "", "table sr-activity-table");
        table.setAttribute("aria-label", "Signing activity");
        const colonnes = table.createTHead().insertRow();
        for (const title of ["App", "Device", "Status", "When"]) {
            colonnes.append(element("th", title));
        }
        const corps = table.createTBody();
        const language = document.documentElement.lang || "en";
        const dateLocale = new Intl.DateTimeFormat(language, { month: "short", day: "numeric" });
        const timeLocale = new Intl.DateTimeFormat(language, { hour: "numeric", minute: "2-digit", hourCycle: "h23" });
        const fullDate = new Intl.DateTimeFormat(language, { dateStyle: "long", timeStyle: "short", hourCycle: "h23" });
        function dateActivite(job) {
            const secondes = job.finished_at ?? job.started_at;
            const cell = element("td", "", "sr-activity-date");
            if (!secondes) { cell.textContent = "—"; return cell; }
            const date = new Date(secondes * 1000);
            const time = element("time", dateLocale.format(date));
            time.dateTime = date.toISOString();
            time.title = [job.started_at && `Started ${fullDate.format(new Date(job.started_at * 1000))}`,
                job.finished_at && `Finished ${fullDate.format(new Date(job.finished_at * 1000))}`].filter(Boolean).join("\n");
            time.setAttribute("aria-label", time.title);
            time.append(element("span", timeLocale.format(date)));
            cell.append(time);
            return cell;
        }
        for (const job of jobs) {
            const row = corps.insertRow();
            row.dataset.jobId = job.id;
            const actionsLabel = { install: "Install", refresh: "Refresh", repair: "Re-sign" };
            const app = row.insertCell();
            app.append(element("strong", job.app_name), element("small", actionsLabel[job.kind] || job.kind, "muted sr-activity-kind"));
            const device = row.insertCell();
            device.append(lien(job.device_name, "/devices/" + encodeURIComponent(job.device_id), "sr-inline-link"));
            const status = row.insertCell();
            const className = ["done", "failed", "running"].includes(job.status) ? job.status : "queued";
            const labels = { done: "Completed", failed: "Failed", running: "In Progress", queued: "Queued", pending: "Pending", cancelled: "Cancelled", canceled: "Cancelled" };
            status.append(element("span", labels[job.status] || job.status, `job-badge job-${classe}`));
            if (job.status === "running") {
                if (job.stage) status.append(element("span", ` - ${job.stage}`, "job-stage"));
                const progression = element("div", "", "job-progress-bar-wrap");
                const barre = element("progress", "", "job-progress-bar");
                barre.max = 100;
                barre.value = job.progress;
                progression.append(barre, element("span", `${job.progress}%`, "job-progress-pct"));
                status.append(progression);
            }
            if (job.error) {
                status.append(element("p", job.error, "error"));
                const actions = element("div", "", "sr-activity-recovery");
                const style = "btn btn-sm btn-secondary";
                const account = encodeURIComponent(job.account_id || "");
                switch (globalThis.tailscaleRelayJobs.typeErreur(job.error)) {
                    case "certificate-limit":
                        actions.append(button("Review Certificates…", () => examinerCertificats(job.id), style));
                        break;
                    case "app-id-limit":
                        if (account) actions.append(lien("Review App IDs", `/accounts?appIDs=${account}`, style));
                        break;
                    case "apple-account":
                        if (account) actions.append(lien("Reconnect Apple Account", `/accounts?reconnect=${account}`, style));
                        break;
                    case "pairing-unreachable":
                        if (!job.latest) break;
                        if (!job.can_retry) {
                            actions.append(document.createTextNode("Drop the original IPA in Apps to retry."));
                            actions.append(lien("Open Apps", cheminApps, style));
                            break;
                        }
                        actions.append(button("Retry over USB", async control => {
                            control.disabled = true;
                            feedback.textContent = "Checking the USB connection…";
                            try {
                                await globalThis.tailscaleRelayJobs.requete("retry_failed_usb", { job_id: job.id });
                                feedback.textContent = "USB retry queued.";
                                await load();
                            } catch (error) {
                                feedback.textContent = globalThis.tailscaleRelayJobs.typeErreur(error.message) === "pairing-unreachable"
                                    ? "Connect this iPhone by USB, unlock it and tap Trust if asked. Then retry."
                                    : "Could not retry this job. Check that the IPA is still saved and no other operation is running.";
                            } finally { control.disabled = false; }
                        }, style));
                        break;
                    case "apple-connection":
                        actions.append(lien("Open Apple Accounts", "/accounts", style));
                        break;
                    case "install-limit":
                    case "main-profile-verification":
                        actions.append(lien("Open Apps", cheminApps, style));
                        break;
                }
                if (actions.childNodes.length) status.append(actions);
            }
            row.append(dateActivite(job));
        }
        expliquerEchecs(table);
        return table;
    }

    function renderActivity(main) {
        const panel = element("section", "", "sr-activity");
        const header = element("div", "", "page-header");
        const status = element("p", "", "sr-activity-status");
        status.setAttribute("role", "status");
        const content = element("div", "", "sr-activity-content");
        content.append(element("p", "Loading activity…", "muted"));
        let minuterie, dernierResultat, lecture = false;
        let effacable = false;
        let effacement = false;
        globalThis.tailscaleRelayRefreshActivity = () => {
            if (!document.querySelector("dialog[open]")) void load();
        };
        async function clear() {
            if (!window.confirm("Clear completed activity? Installation logs will still be available.")) return;
            clearTimeout(minuterie);
            effacement = true;
            try {
                await bridge.postMessage({ action: "clearActivity" });
                effacable = false;
                status.textContent = "Completed activity cleared.";
            } catch { status.textContent = "Could not clear activity. Try again."; }
            finally { effacement = false; }
            await load();
        }

        async function load() {
            if (!panel.isConnected || lecture || effacement) return;
            lecture = true;
            clearTimeout(minuterie);
            try {
                const { jobs, canClear } = await bridge.postMessage({ action: "activity" });
                if (!panel.isConnected) return;
                const result = JSON.stringify(jobs);
                if (result !== dernierResultat) {
                    const oldRows = [...content.querySelectorAll("tr[data-job-id]")];
                    const expanded = new Set(oldRows.filter(row => row.querySelector("details[open]")).map(row => row.dataset.jobId));
                    const focused = document.activeElement;
                    const focusID = focused?.closest("tr[data-job-id]")?.dataset.jobId;
                    const focusLabel = focused?.textContent;
                    content.replaceChildren(tableauActivite(jobs, load, status));
                    for (const row of content.querySelectorAll("tr[data-job-id]")) {
                        const details = row.querySelector("details");
                        if (details && expanded.has(row.dataset.jobId)) details.open = true;
                        if (row.dataset.jobId === focusID) {
                            [...row.querySelectorAll("button,a,summary")].find(control => control.textContent === focusLabel)?.focus({preventScroll: true});
                        }
                    }
                    dernierResultat = result;
                }
                effacable = canClear;
                if (status.textContent === "Could not refresh activity.") status.textContent = "";
                if (jobs.some(job => ["running", "queued", "pending"].includes(job.status))) {
                    minuterie = setTimeout(load, 3000);
                }
            } catch {
                if (dernierResultat === undefined) content.replaceChildren(element("p", "Could not load activity.", "muted"));
                else if (!status.textContent) status.textContent = "Could not refresh activity.";
            } finally {
                lecture = false;
            }
        }

        const more = button("More", async button => {
            if (button.dataset.menuOpen) return;
            button.dataset.menuOpen = "1";
            const rect = button.getBoundingClientRect();
            try {
                const action = await bridge.postMessage({
                    action: "activityActions", x: String(rect.left), y: String(rect.bottom), clear: effacable && !lecture && !effacement ? "1" : "0",
                });
                if (!panel.isConnected) return;
                if (action === "logs") await bridge.postMessage({ action: "installLogs" });
                if (action === "clear" && effacable && !lecture && !effacement) await clear();
            } catch { status.textContent = "Could not open the action. Try again."; }
            finally { delete button.dataset.menuOpen; }
        }, "btn btn-secondary sr-toolbar-menu");
        more.setAttribute("aria-label", "More activity actions");
        more.setAttribute("aria-haspopup", "menu");
        const actions = element("div", "", "sr-actions");
        actions.append(more);
        header.append(element("h1", "Activity"), actions);
        panel.append(header, status, content);
        main.prepend(panel);
        void load();
    }

    function expliquerEchecs(main) {
        for (const error of main.querySelectorAll(".job-failed ~ .error")) {
            if (error.classList.contains("sr-job-error-raw")) continue;
            const text = error.textContent.trim();
            const message = globalThis.tailscaleRelayJobs.messageErreur(text, "The operation failed. Open Technical Details for the reason.");
            const resume = element("p", message, "sr-job-error-summary");
            const details = element("details", "", "sr-job-error-details");
            details.append(element("summary", "Technical details"), element("pre", text));
            error.classList.add("sr-job-error-raw");
            error.after(resume, details);
        }
    }

    let openDialog;

    function refresh() {
        const root = document.documentElement;
        const main = document.querySelector("main.main-content");
        if (!main) return;
        const path = location.pathname;
        const active = root.dataset.srView === "app";
        if (!globalThis.tailscaleRelayWebBridge) {
            const isOpen = Boolean(document.querySelector("dialog[open]"));
            if (openDialog !== isOpen) {
                openDialog = isOpen;
                void bridge.postMessage({ action: "navigationDialog", open: String(isOpen) })
                    .catch(() => { openDialog = undefined; });
            }
        }
        const appsSection = active && path === "/" && location.search === "?view=apps";
        root.toggleAttribute("data-sr-apps", appsSection);
        const route = location.pathname + location.search;
        if (active && seenRoute !== route) {
            seenRoute = route;
            void bridge.postMessage({ action: "windowNavigation" }).catch(() => { seenRoute = undefined; });
        } else if (!active) seenRoute = undefined;
        main.classList.toggle("sr-device-detail", path.startsWith("/devices/"));
        if (!path.startsWith("/devices/")) {
            deviceDetails = undefined;
            main.removeAttribute("data-sr-tv-device");
        }
        const appsPanel = main.querySelector(":scope > .sr-app-catalog");
        if (appsSection) {
            if (!appsPanel) catalogue(main);
        } else { appsPanel?.remove(); }

        if (active && path === "/accounts") {
            globalThis.tailscaleRelayCatalogue.accountCertificates(main);
        } else {
            main.querySelector(".sr-account-certificates")?.remove();
        }

        const activityPanel = main.querySelector(":scope > .sr-activity");
        if (active && path === "/queue") {
            if (!activityPanel) renderActivity(main);
        } else { activityPanel?.remove(); }

        if (path === "/devices" && (active || root.dataset.srView === "setup-0")) {
            if (!globalThis.tailscaleRelayWebBridge) ajouterIPhone(main);
            if (active) deviceList(main);
        }

        const title = main.querySelector(".page > .page-header");
        if (active && title && !controls.has(title)) {
            if (path === "/") title.querySelector("h1").textContent = "Overview";
            controls.add(title);
        }
        if (active && path === "/" && !appsSection) {
            for (const manageApps of main.querySelectorAll('.device-card-footer > a[href^="/devices/"]')) {
                const card = manageApps.closest(".device-card");
                const name = card?.querySelector(".device-card-header > .device-name");
                if (name && !name.parentElement.querySelector(".sr-overview-device-link")) {
                    const fiche = lien("", manageApps.getAttribute("href"), "sr-overview-device-link");
                    fiche.setAttribute("aria-label", `Manage ${nom.textContent.trim()}`);
                    card.classList.add("sr-overview-device-card");
                    name.after(fiche);
                }
                manageApps.setAttribute("href", cheminApps);
            }
            const grid = main.querySelector(".device-grid");
            presenterAppareils(grid, [...main.querySelectorAll(".sr-overview-device-link")]);
            overviewRefreshState(grid);
            const empty = main.querySelector(".page > .empty-state");
            if (empty && !controls.has(empty)) {
                const emptyTitle = element("h2", "Add your first device");
                const help = globalThis.tailscaleRelayWebBridge ? "Register an iPhone or iPad with its Remote Pairing file."
                    : "Find your iPhone on USB, Wi-Fi or Tailscale.";
                const addPath = globalThis.tailscaleRelayWebBridge ? "/devices?add=1" : "/devices";
                empty.replaceChildren(emptyTitle, element("p", help),
                    lien("Add a Device", addPath, "btn btn-primary"));
                controls.add(empty);
            }
        } else if (overviewRefresh) {
            clearTimeout(overviewRefresh.timer);
            for (const panel of overviewRefresh.grid.querySelectorAll(".sr-overview-refresh:popover-open")) panel.hidePopover();
            overviewRefresh = undefined;
        }
        if (active && /^\/devices\/[^/]+/.test(path)) devicePage(main, path);
    }

    const dom = new MutationObserver(refresh);
    dom.observe(document.body, {
        childList: true, characterData: true, subtree: true, attributes: true, attributeFilter: ["open"],
    });
    dom.observe(document.documentElement, {
        attributes: true, attributeFilter: ["data-sr-view"],
    });
    window.addEventListener("popstate", refresh);
    if (window.navigation) window.navigation.addEventListener("currententrychange", refresh);
    refresh();
})();
