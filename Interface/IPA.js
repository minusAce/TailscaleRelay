(() => {
    if (location.origin !== "http://127.0.0.1:18784" && !globalThis.tailscaleRelayWebBridge) return;

    function message(zone) {
        const text = document.createElement("span");
        text.className = "sr-ipa-message";
        text.setAttribute("role", "status");
        zone.append(text);
        return text;
    }

    function brancherDepot(zone, deposer, status = message(zone), survol = zone, multiple = false) {
        const files = e => Array.from(e.dataTransfer?.types ?? []).includes("Files");
        zone.addEventListener("dragover", e => {
            if (!files(e)) return;
            e.preventDefault();
            e.stopPropagation();
            e.dataTransfer.dropEffect = "copy";
            survol.classList.add("sr-ipa-over");
        });
        zone.addEventListener("dragleave", e => {
            if (!zone.contains(e.relatedTarget)) survol.classList.remove("sr-ipa-over");
        });
        zone.addEventListener("drop", e => {
            survol.classList.remove("sr-ipa-over");
            if (!files(e)) return;
            e.preventDefault();
            e.stopPropagation();
            const transfert = e.dataTransfer;
            const fichiersDeposes = Array.from(transfert.files);
            if (!multiple && fichiersDeposes.length > 1) {
                status.textContent = "Drop one IPA at a time.";
                return;
            }
            if (!fichiersDeposes.length || fichiersDeposes.some(file => !/\.ipa$/i.test(file.name) || !file.size) ||
                Array.from(transfert.items ?? []).some(item => item.webkitGetAsEntry?.()?.isDirectory)) {
                status.textContent = "Choose one or more .ipa files.";
                return;
            }
            status.textContent = "";
            deposer(multiple ? fichiersDeposes : fichiersDeposes[0], status);
        });
    }

    async function requete(action, valeurs = {}, signal = AbortSignal.timeout(8000)) {
        const response = await fetch(`/api/${action}11318273670462819093`, {
            method: "POST",
            headers: {
                Accept: "application/json",

                ...(action === "manage_app_ids" ? { "X-TailscaleRelay-App-IDs": "manage" } : {}),
                ...(action === "install_library_ipa" && valeurs.reuse_app_id ? { "X-TailscaleRelay-App-IDs": "reuse" } : {}),
                ...(action === "remove_library_ipa" ? { "X-TailscaleRelay-Library": "remove" } : {}),
                ...(action === "app_documents" ? { "X-TailscaleRelay-Documents": "1" } : {}),
                ...(action === "retry_failed_usb" ? { "X-TailscaleRelay-Recovery": "1" } : {}),
            },
            body: new URLSearchParams(valeurs),
            redirect: "error",
            signal,
        });
        if (!response.ok) {
            const error = new Error(await response.text());
            error.http = response.status;
            throw error;
        }
        return response.json();
    }

    async function suivreJob(job, active, progression) {
        const fin = Date.now() + 90000;
        while (active() && Date.now() < fin) {
            const state = await requete("job_status", { job_id: job });
            if (!active()) return;
            if (["done", "failed", "cancelled", "canceled"].includes(state.status)) return state;
            progression(state);
            await new Promise(resolve => setTimeout(resolve, 1800));
        }
    }

    function typeErreur(text = "") {
        if (typeof text !== "string") return "";
        const code = /\[(certificate-limit|pairing-unreachable|install-limit|app-id-limit|apple-account|apple-connection|main-profile-verification)\]/.exec(text);
        if (code) return code[1];
        if (text.includes("ApplicationVerificationFailed") && /maximum number of installed apps/i.test(text)) return "install-limit";
        if (/not enough available app ids/i.test(text)) return "app-id-limit";
        return "";
    }

    function messageErreur(text, secours) {
        switch (typeErreur(text)) {
            case "certificate-limit": return "Apple refused to create a development certificate because the account limit was reached (7460).";
            case "pairing-unreachable": return "The iPhone’s Apple pairing service is unreachable. Check its connection and try again.";
            case "install-limit": return "This iPhone has no free developer app slots. Remove a development app on the iPhone, then retry.";
            case "app-id-limit": return "This Apple Account has too few App IDs available for this IPA.";
            case "apple-account": return "Apple no longer accepts this account’s sign-in. Reconnect the Apple Account.";
            case "apple-connection": return "TailscaleRelay could not reach the Apple sign-in service. Check the internet connection on the computer running TailscaleRelay and try again.";
            case "main-profile-verification": return "The iPhone rejected this build signed with the main profile. Try Separate Profiles or remove the affected extensions in IPA Workshop.";
            default: return secours;
        }
    }

    function appIDQuota(needed, available) {
        const known = Number.isInteger(available) && available >= 0;
        const blocked = known && needed > available;
        const text = `${needed} new ${needed === 1 ? "App ID" : "App IDs"}` + (known ? ` · ${available} available` : "");
        return { blocked, text };
    }

    globalThis.tailscaleRelayJobs = { requete, suivreJob, typeErreur, messageErreur, appIDQuota };
    window.dispatchEvent(new Event("tailscalerelay:jobs-ready"));

    globalThis.tailscaleRelayProfileChoice = ({ statusChanged, useSharedId }) => {
        const bloc = document.createElement("section");
        bloc.className = "sr-profile-choice sr-app-id-preview";
        bloc.hidden = true;
        const label = document.createElement("label");
        label.className = "sr-app-ipa-refresh";
        const input = document.createElement("input");
        input.type = "checkbox";
        label.append(input, "Use Main Profile");
        const detail = document.createElement("p");
        detail.className = "muted sr-profile-help";
        detail.textContent = "By default, extensions get separate profiles. With a shared profile, widgets and other extensions might not work, and iOS may reject the installation.";
        const quota = document.createElement("p");
        quota.setAttribute("role", "status");
        const checkAgain = document.createElement("button");
        checkAgain.type = "button";
        checkAgain.className = "btn sr-link";
        checkAgain.textContent = "Check Again";
        checkAgain.hidden = true;
        checkAgain.addEventListener("click", () => controls.check(checkedIPA, checkedAccount));
        bloc.append(label, detail, quota, checkAgain);
        let pending = false, blocked = false, failed = false, result, request = 0;
        let checkedIPA, checkedAccount;
        function effectiveResult() {
            if (!result?.sharedIosId || !useSharedId?.(result.sharedIosId)) return result;
            const rows = result.sharedRows ?? result.rows.map(row => row.extension
                ? row : { ...row, identifier: result.sharedIosId, registered: true });
            const reused = rows.filter(row => row.registered).length;
            return { ...result, new: rows.length - reused, reused, rows };
        }
        function render() {
            const result = effectiveResult();
            blocked = false;
            if (result) {
                const mainNew = Number(result.rows.some(row => !row.extension && !row.registered));
                const newCount = input.checked ? mainNew : result.new;
                const savings = result.new - mainNew;
                const plan = appIDQuota(newCount, result.available);
                blocked = plan.blocked;
                quota.textContent = plan.text +
                    (!label.hidden && savings > 0 ? ` · ${input.checked ? "Saves" : "Main profile saves"} ${savings}` : "");
            }
            quota.classList.toggle("sr-app-issue", blocked);
            checkAgain.hidden = pending || (!blocked && !failed);
            statusChanged?.();
        }
        input.addEventListener("change", render);
        const controls = {
            bloc, input, quota, render,
            get result() { return effectiveResult(); }, get pending() { return pending; }, get blocked() { return blocked; },
            get selected() { return !bloc.hidden && input.checked; },
            set enabled(value) { input.disabled = !value; },
            async check(ipa, account, { reset = false } = {}) {
                checkedIPA = ipa;
                checkedAccount = account;
                const id = ++request;
                if (reset) input.checked = false;
                result = undefined;
                pending = failed = false;
                const canReuse = Boolean(ipa?.extensions?.length);
                bloc.hidden = !ipa?.bundleId;
                label.hidden = detail.hidden = !canReuse;
                if (!canReuse) input.checked = false;
                quota.textContent = "";
                if (!account || !ipa || bloc.hidden) { render(); return; }
                const info = ipa.id ? {} : { identifiers_json: JSON.stringify({
                    ...ipa, platforms: ipa.platforms || [], extensions: ipa.extensions || [],
                }) };
                pending = true;
                quota.textContent = "Checking App IDs with Apple…";
                render();
                try {
                    const data = await requete("preview_app_ids", {
                        package_id: ipa.id || "", account_id: account, ...info,
                    }, AbortSignal.timeout(45000));
                    if (id !== request) return;
                    result = data;
                } catch (error) {
                    if (id !== request) return;
                    failed = true;
                    quota.textContent = messageErreur(error.message, "Could not check App IDs. TailscaleRelay will check again when signing.");
                } finally {
                    if (id === request) { pending = false; render(); }
                }
            },
        };
        return controls;
    };

    function lireIPA(file) {
        return new Promise((resolve, reject) => {
            const lecteur = new FileReader();
            lecteur.onload = () => resolve(String(lecteur.result).split(",", 2)[1]);
            lecteur.onerror = lecteur.onabort = reject;
            lecteur.readAsDataURL(file);
        });
    }

    globalThis.tailscaleRelayAppInstaller = (panel, refresh, revoirLot, optionsSetup = {}) => {
        function element(tag, text = "", className = "") {
            const noeud = document.createElement(tag);
            noeud.textContent = text;
            noeud.className = className;
            return noeud;
        }
        function lien(text, url) {
            const noeud = element("a", text);
            noeud.href = url;
            return noeud;
        }
        function selection(text) {
            const label = element("label", text, "form-field");
            const field = element("select");
            label.append(field);
            installation.append(label);
            field.addEventListener("change", () => {
                if (etatInstallation === "installed") {
                    etatInstallation = "";
                    status.textContent = "";
                }
                actualiserBouton();
            });
            return field;
        }
        function options(field, rows, name, invitation) {
            field.replaceChildren(new Option(invitation, ""), ...rows.map(row => new Option(row[name], row.id)));
            if (rows.length === 1) field.value = rows[0].id;
        }

        const zone = element("section", "", "sr-app-ipa");
        const header = element("div", "", "sr-app-ipa-heading");
        const text = element("div");
        const nomFichier = element("p", "Drop an IPA here", "sr-app-ipa-filename");
        const depot = element("p", "Drop more IPAs to build a batch", "sr-ipa-hint");
        depot.hidden = true;
        text.classList.add("sr-app-ipa-copy");
        text.append(element("h2", "Install an IPA"), nomFichier, depot);
        const choose = element("button", "Choose IPA…", "btn btn-secondary");
        choose.type = "button";
        const cancel = element("button", "Cancel", "btn btn-secondary");
        cancel.type = "button";
        cancel.hidden = true;
        cancel.addEventListener("click", e => {
            if (!e.isTrusted || busy) return;
            viderSelection();
            choose.focus({ preventScroll: true });
        });
        const input = element("input");
        input.type = "file";
        input.accept = ".ipa";
        input.multiple = !optionsSetup.firstApp;
        input.hidden = true;
        choose.addEventListener("click", e => { if (e.isTrusted) input.click(); });
        input.addEventListener("change", () => {
            if (input.files.length) ajouterFichiers(Array.from(input.files));
            input.value = "";
        });
        const controls = element("div", "", "sr-actions sr-app-ipa-commands");
        controls.append(cancel, choose);
        header.append(text, controls, input);
        const form = element("div", "", "sr-app-ipa-fields");
        form.hidden = true;
        const installation = element("div", "", "sr-app-ipa-fields sr-native-ipa-fields");
        const device = selection("Device");
        const deviceLabel = device.parentElement.firstChild;
        const account = selection("Apple Account");
        const preview = element("div", "", "sr-install-preview");
        const comparison = element("p", "", "sr-install-comparison");
        comparison.setAttribute("role", "status");
        form.append(preview, installation);
        installation.append(comparison);
        const autoRefresh = element("label", "", "sr-app-ipa-refresh");
        const conserver = element("input");
        conserver.type = "checkbox";
        conserver.checked = true;
        autoRefresh.append(conserver, "Store IPA for auto-refresh");
        const installer = element("button", "Install", "btn btn-primary");
        installer.type = "button";
        installer.setAttribute("aria-live", "polite");
        installer.disabled = true;
        installer.addEventListener("click", e => { if (e.isTrusted) void installerIPA(); });
        installation.append(autoRefresh, installer);
        const lot = element("div", "", "sr-app-ipa-batch");
        lot.hidden = true;
        const list = element("ul", "", "sr-app-ipa-list");
        const revoir = element("button", "Review Batch…", "btn btn-primary");
        revoir.type = "button";
        revoir.addEventListener("click", e => { if (e.isTrusted) void ouvrirLot(); });
        lot.append(list, revoir);
        zone.append(header, form, lot);
        const status = message(zone);
        panel.append(zone);
        brancherDepot(panel, ajouterFichiers, status, zone, !optionsSetup.firstApp);

        const selectionIPA = [];
        let file;
        let infos;
        let apps = [];
        let busy = false;
        let etatInstallation = "";
        let chargement = 0;
        let inspectionsEnCours = false;
        const profile = globalThis.tailscaleRelayProfileChoice({ statusChanged: actualiserBouton });
        installation.insertBefore(profile.bloc, autoRefresh);
        let cibleProfil;
        function verifierProfil() {
            const target = infos && globalThis.tailscaleRelayCatalogue.comparison(infos, apps, device.value, account.value).target;
            if ((target?.id ?? null) !== cibleProfil) {
                cibleProfil = target?.id ?? null;
                profile.input.checked = Boolean(target?.useMainProfile);
            }
            void profile.check(infos, account.value);
        }
        account.addEventListener("change", verifierProfil);
        device.addEventListener("change", verifierProfil);
        function actualiserBouton() {
            const title = etatInstallation === "installing" ? "Installing..." : etatInstallation === "installed" ? "Installed"
                : profile.pending ? "Checking…" : profile.blocked ? "App ID Limit" : "Install";
            if (installer.textContent !== title) installer.textContent = title;
            installer.dataset.installState = etatInstallation;
            installer.disabled = busy || etatInstallation === "installed" || !file || !device.value || !account.value || profile.pending || profile.blocked;
            if (infos && !busy && device.value && account.value) {
                const notice = globalThis.tailscaleRelayCatalogue.comparison(infos, apps, device.value, account.value);
                comparison.textContent = notice.text;
                comparison.classList.toggle("sr-app-issue", Boolean(notice.warning));
            }
        }
        async function destinationChangee() {
            etatInstallation = "";
            installation.hidden = false;
            status.textContent = "";
            if (!file) return;
            const attempt = chargement;
            device.replaceChildren();
            account.replaceChildren();
            comparison.textContent = "";
            actualiserBouton();
            const target = "iPhone or iPad";
            deviceLabel.textContent = "iPhone or iPad";
            status.textContent = "Loading devices and Apple Accounts…";
            const courant = () => attempt === chargement && zone.isConnected;
            try {
                const [disponibles, accounts, installedList] = await Promise.all([
                    requete("list_devices"), requete("list_accounts"), globalThis.tailscaleRelayCatalogue.installedApps(),
                ]);
                if (!courant()) return;
                apps = installedList;
                const devices = disponibles;
                options(device, devices, "name", `Choose an ${target}…`);
                options(account, accounts, "apple_id", "Choose an Apple Account…");
                verifierProfil();
                status.replaceChildren(
                    ...(!devices.length ? [lien("Pair an iPhone or iPad", "/devices")] : []),
                    ...(!devices.length && !accounts.length ? [" · "] : []),
                    ...(!accounts.length ? [lien("Connect an Apple Account", "/accounts")] : []),
                );
                actualiserBouton();
            } catch {
                if (courant()) status.textContent = "Could not load devices or Apple Accounts.";
            }
        }
        function statutActivite(text = "") {
            status.replaceChildren(...(text ? [`${texte} `] : []), lien("Open Activity", "/queue"));
        }

        function afficherSelection() {
            ++chargement;
            etatInstallation = "";
            const single = selectionIPA.length === 1 ? selectionIPA[0] : undefined;
            const premierFichier = single?.file;
            file = undefined;
            infos = undefined;
            cibleProfil = undefined;
            void profile.check(null, "", { reset: true });
            apps = [];
            preview.replaceChildren();
            device.replaceChildren();
            account.replaceChildren();
            comparison.textContent = "";
            comparison.classList.remove("sr-app-issue");
            form.hidden = true;
            if (!selectionIPA.length) {
                conserver.checked = true;
            }
            const nombre = selectionIPA.length;
            cancel.hidden = nombre === 0;
            depot.hidden = optionsSetup.firstApp || nombre === 0;
            choose.textContent = nombre ? "Add IPAs…" : "Choose IPA…";
            nomFichier.textContent = premierFichier?.name ?? (nombre ? `${nombre} IPAs selected` : "Drop an IPA here");
            status.textContent = "";
            actualiserBouton();
            lot.hidden = nombre < 2;
            list.replaceChildren();
            revoir.disabled = busy || selectionIPA.some(item => !item.infos);
            if (!lot.hidden) {
                for (const item of selectionIPA) {
                    const row = element("li");
                    const name = element("span", item.file.name);
                    const state = element("small", item.error || (item.infos ? "" : "Checking…"));
                    const remove = element("button", "Remove", "btn btn-secondary");
                    remove.type = "button";
                    remove.disabled = busy;
                    remove.setAttribute("aria-label", `Remove ${item.fichier.name} from batch`);
                    remove.addEventListener("click", e => {
                        if (!e.isTrusted || busy) return;
                        const index = selectionIPA.indexOf(item);
                        if (index < 0) return;
                        selectionIPA.splice(index, 1);
                        item.controle.abort();
                        afficherSelection();
                        const next = list.children[Math.min(index, list.children.length - 1)]?.querySelector("button");
                        (lot.hidden ? choose : next ?? choose).focus({ preventScroll: true });
                    });
                    const fichierEtEtat = element("div");
                    fichierEtEtat.append(name);
                    if (state.textContent) fichierEtEtat.append(state);
                    row.append(fichierEtEtat, remove);
                    list.append(row);
                }
                return;
            }
            if (!single) return;
            if (!single.infos) {
                status.textContent = single.error || "Checking the IPA…";
                return;
            }
            file = single.file;
            infos = single.infos;
            preview.replaceChildren(globalThis.tailscaleRelayCatalogue.packageDetails(infos));
            form.hidden = false;
            void destinationChangee();
        }

        function viderSelection() {
            for (const item of selectionIPA.splice(0)) item.controle.abort();
            afficherSelection();
        }

        function ajouterFichiers(files) {
            if (busy) { status.textContent = "Wait for the current operation to finish."; return; }
            if (optionsSetup.firstApp || etatInstallation === "installed") viderSelection();
            const ajoutes = [];
            for (const file of (optionsSetup.firstApp ? files.slice(0, 1) : files)) {
                if (selectionIPA.some(item => item.file.name === file.name &&
                    item.file.size === file.size && item.file.lastModified === file.lastModified)) continue;
                if (selectionIPA.length === 32) break;
                const item = { file, controle: new AbortController() };
                selectionIPA.push(item);
                ajoutes.push(item);
            }
            if (ajoutes.length) {
                afficherSelection();
                void inspecterSelection();
            }
            if (selectionIPA.length === 32) status.textContent = "A batch can contain up to 32 IPAs.";
            else if (!ajoutes.length) status.textContent = "This selection already contains those IPAs.";
        }

        async function inspecterSelection() {
            if (inspectionsEnCours) return;
            inspectionsEnCours = true;
            try {
                let item;
                while (zone.isConnected && (item = selectionIPA.find(row => !row.infos && !row.error))) {
                    await inspecter(item);
                }
            } finally {
                inspectionsEnCours = false;
            }
        }

        async function inspecter(item) {
            const { file, controle } = item;
            try {
                const signature = new Uint8Array(await file.slice(0, 4).arrayBuffer());
                if (controle.signal.aborted) return;
                if (!/\.ipa$/i.test(file.name) || signature.join() !== "80,75,3,4") {
                    throw new Error("Choose a valid .ipa file.");
                }
                item.infos = await globalThis.tailscaleRelayCatalogue.upload("inspect", file, controle.signal);
            } catch (error) {
                item.error = globalThis.tailscaleRelayCatalogue.readableError(error, "Could not read the IPA.");
            }
            if (selectionIPA.includes(item) && zone.isConnected) afficherSelection();
        }

        async function ouvrirLot() {
            if (busy || revoir.disabled || selectionIPA.length < 2) return;
            const elements = [...selectionIPA];
            await revoirLot(elements.map(item => item.infos), {
                async archive(progression) {
                    const paquets = [];
                    for (const [index, item] of elements.entries()) {
                        progression(`Preparing IPA ${index + 1} of ${elements.length}…`);
                        item.pkg ??= await globalThis.tailscaleRelayCatalogue.upload("import", item.file);
                        paquets.push(item.pkg);
                    }
                    progression("Queuing batch…");
                    return paquets;
                },
                onStarted() {
                    viderSelection();
                    void refresh();
                },
            });
        }

        async function installerIPA() {
            if (installer.disabled || busy) return;
            const profilPrincipal = profile.selected;
            busy = true;
            etatInstallation = "installing";
            profile.enabled = false;
            choose.disabled = cancel.disabled = device.disabled = account.disabled = conserver.disabled = true;
            actualiserBouton();
            status.textContent = "Reading IPA…";
            let transmis = false;
            try {
                const ipa = await lireIPA(file);
                if (!zone.isConnected) return;
                status.textContent = "Queuing installation…";
                transmis = true;
                const job = await requete("install_ipa", {
                    device_id: device.value,
                    account_id: account.value,
                    ipa_bytes_b64: ipa,
                    store: String(conserver.checked),
                    use_main_profile: String(profilPrincipal),
                }, AbortSignal.timeout(120000));
                if (typeof job !== "string" || !job) throw new Error("No installation job");
                await optionsSetup.onQueued?.(job);
                statutActivite("Installation queued.");
                void refresh();
                const state = await suivreJob(job, () => zone.isConnected, courant => {
                    statutActivite(courant.status === "running" ? "" : "Installation queued.");
                });
                if (!zone.isConnected) return;
                if (state?.status === "done") {
                    etatInstallation = "installed";
                    status.textContent = "";
                    void refresh();
                } else if (["failed", "cancelled", "canceled"].includes(state?.status)) {
                    statutActivite(state.status === "failed" ? messageErreur(state.error, "Installation failed.") : "Installation was cancelled.");
                    void refresh();
                } else {
                    viderSelection();
                    statutActivite("Installation is still in progress.");
                }
            } catch (error) {
                if (!zone.isConnected) return;
                if (error.http === 413) status.textContent = "This IPA is too large for TailscaleRelay.";
                else if (typeErreur(error.message) === "pairing-unreachable") status.textContent = messageErreur(error.message);
                else if (transmis && error.http && error.http < 500) {
                    statutActivite(messageErreur(error.message, "Could not queue the installation. Check the selection and try again."));
                } else if (transmis) {
                    viderSelection();
                    statutActivite("Could not confirm the installation.");
                } else status.textContent = "Could not read this IPA. Choose the file again.";
            } finally {
                busy = false;
                if (etatInstallation === "installing") etatInstallation = "";
                profile.enabled = true;
                choose.disabled = cancel.disabled = device.disabled = account.disabled = conserver.disabled = false;
                actualiserBouton();
            }
        }
    };

})();
