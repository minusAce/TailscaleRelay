(() => {
    if (location.origin !== "http://127.0.0.1:18784" && !globalThis.sideRelayWebBridge) return;

    function message(zone) {
        const texte = document.createElement("span");
        texte.className = "sr-ipa-message";
        texte.setAttribute("role", "status");
        zone.append(texte);
        return texte;
    }

    function brancherDepot(zone, deposer, statut = message(zone), survol = zone, multiple = false) {
        const fichiers = e => Array.from(e.dataTransfer?.types ?? []).includes("Files");
        zone.addEventListener("dragover", e => {
            if (!fichiers(e)) return;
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
            if (!fichiers(e)) return;
            e.preventDefault();
            e.stopPropagation();
            const transfert = e.dataTransfer;
            const fichiersDeposes = Array.from(transfert.files);
            if (!multiple && fichiersDeposes.length > 1) {
                statut.textContent = "Drop one IPA at a time.";
                return;
            }
            if (!fichiersDeposes.length || fichiersDeposes.some(fichier => !/\.ipa$/i.test(fichier.name) || !fichier.size) ||
                Array.from(transfert.items ?? []).some(item => item.webkitGetAsEntry?.()?.isDirectory)) {
                statut.textContent = "Choose one or more .ipa files.";
                return;
            }
            statut.textContent = "";
            deposer(multiple ? fichiersDeposes : fichiersDeposes[0], statut);
        });
    }

    async function requete(action, valeurs = {}, signal = AbortSignal.timeout(8000)) {
        const reponse = await fetch(`/api/${action}11318273670462819093`, {
            method: "POST",
            headers: {
                Accept: "application/json",

                ...(action === "manage_app_ids" ? { "X-SideRelay-App-IDs": "manage" } : {}),
                ...(action === "install_library_ipa" && valeurs.reuse_app_id ? { "X-SideRelay-App-IDs": "reuse" } : {}),
                ...(action === "remove_library_ipa" ? { "X-SideRelay-Library": "remove" } : {}),
                ...(action === "app_documents" ? { "X-SideRelay-Documents": "1" } : {}),
                ...(action === "retry_failed_usb" ? { "X-SideRelay-Recovery": "1" } : {}),
            },
            body: new URLSearchParams(valeurs),
            redirect: "error",
            signal,
        });
        if (!reponse.ok) {
            const erreur = new Error(await reponse.text());
            erreur.http = reponse.status;
            throw erreur;
        }
        return reponse.json();
    }

    async function suivreJob(job, actif, progression) {
        const fin = Date.now() + 90000;
        while (actif() && Date.now() < fin) {
            const etat = await requete("job_status", { job_id: job });
            if (!actif()) return;
            if (["done", "failed", "cancelled", "canceled"].includes(etat.status)) return etat;
            progression(etat);
            await new Promise(resolve => setTimeout(resolve, 1800));
        }
    }

    function typeErreur(texte = "") {
        if (typeof texte !== "string") return "";
        const code = /\[(certificate-limit|pairing-unreachable|install-limit|app-id-limit|apple-account|apple-connection|main-profile-verification)\]/.exec(texte);
        if (code) return code[1];
        if (texte.includes("ApplicationVerificationFailed") && /maximum number of installed apps/i.test(texte)) return "install-limit";
        if (/not enough available app ids/i.test(texte)) return "app-id-limit";
        return "";
    }

    function messageErreur(texte, secours) {
        switch (typeErreur(texte)) {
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

    globalThis.sideRelayJobs = { requete, suivreJob, typeErreur, messageErreur, appIDQuota };
    window.dispatchEvent(new Event("siderelay:jobs-ready"));

    globalThis.sideRelayProfileChoice = ({ statusChanged, useSharedId }) => {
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

    function lireIPA(fichier) {
        return new Promise((resolve, reject) => {
            const lecteur = new FileReader();
            lecteur.onload = () => resolve(String(lecteur.result).split(",", 2)[1]);
            lecteur.onerror = lecteur.onabort = reject;
            lecteur.readAsDataURL(fichier);
        });
    }

    globalThis.sideRelayAppInstaller = (panneau, actualiser, revoirLot, optionsSetup = {}) => {
        function element(tag, texte = "", classe = "") {
            const noeud = document.createElement(tag);
            noeud.textContent = texte;
            noeud.className = classe;
            return noeud;
        }
        function lien(texte, url) {
            const noeud = element("a", texte);
            noeud.href = url;
            return noeud;
        }
        function selection(texte) {
            const etiquette = element("label", texte, "form-field");
            const champ = element("select");
            etiquette.append(champ);
            installation.append(etiquette);
            champ.addEventListener("change", () => {
                if (etatInstallation === "installed") {
                    etatInstallation = "";
                    statut.textContent = "";
                }
                actualiserBouton();
            });
            return champ;
        }
        function options(champ, lignes, nom, invitation) {
            champ.replaceChildren(new Option(invitation, ""), ...lignes.map(ligne => new Option(ligne[nom], ligne.id)));
            if (lignes.length === 1) champ.value = lignes[0].id;
        }

        const zone = element("section", "", "sr-app-ipa");
        const entete = element("div", "", "sr-app-ipa-heading");
        const texte = element("div");
        const nomFichier = element("p", "Drop an IPA here", "sr-app-ipa-filename");
        const depot = element("p", "Drop more IPAs to build a batch", "sr-ipa-hint");
        depot.hidden = true;
        texte.classList.add("sr-app-ipa-copy");
        texte.append(element("h2", "Install an IPA"), nomFichier, depot);
        const choisir = element("button", "Choose IPA…", "btn btn-secondary");
        choisir.type = "button";
        const annuler = element("button", "Cancel", "btn btn-secondary");
        annuler.type = "button";
        annuler.hidden = true;
        annuler.addEventListener("click", e => {
            if (!e.isTrusted || occupe) return;
            viderSelection();
            choisir.focus({ preventScroll: true });
        });
        const entree = element("input");
        entree.type = "file";
        entree.accept = ".ipa";
        entree.multiple = !optionsSetup.firstApp;
        entree.hidden = true;
        choisir.addEventListener("click", e => { if (e.isTrusted) entree.click(); });
        entree.addEventListener("change", () => {
            if (entree.files.length) ajouterFichiers(Array.from(entree.files));
            entree.value = "";
        });
        const commandes = element("div", "", "sr-actions sr-app-ipa-commands");
        commandes.append(annuler, choisir);
        entete.append(texte, commandes, entree);
        const formulaire = element("div", "", "sr-app-ipa-fields");
        formulaire.hidden = true;
        const installation = element("div", "", "sr-app-ipa-fields sr-native-ipa-fields");
        const appareil = selection("Device");
        const libelleAppareil = appareil.parentElement.firstChild;
        const compte = selection("Apple Account");
        const apercu = element("div", "", "sr-install-preview");
        const comparaison = element("p", "", "sr-install-comparison");
        comparaison.setAttribute("role", "status");
        formulaire.append(apercu, installation);
        installation.append(comparaison);
        const renouvellement = element("label", "", "sr-app-ipa-refresh");
        const conserver = element("input");
        conserver.type = "checkbox";
        conserver.checked = true;
        renouvellement.append(conserver, "Store IPA for auto-refresh");
        const installer = element("button", "Install", "btn btn-primary");
        installer.type = "button";
        installer.setAttribute("aria-live", "polite");
        installer.disabled = true;
        installer.addEventListener("click", e => { if (e.isTrusted) void installerIPA(); });
        installation.append(renouvellement, installer);
        const lot = element("div", "", "sr-app-ipa-batch");
        lot.hidden = true;
        const liste = element("ul", "", "sr-app-ipa-list");
        const revoir = element("button", "Review Batch…", "btn btn-primary");
        revoir.type = "button";
        revoir.addEventListener("click", e => { if (e.isTrusted) void ouvrirLot(); });
        lot.append(liste, revoir);
        zone.append(entete, formulaire, lot);
        const statut = message(zone);
        panneau.append(zone);
        brancherDepot(panneau, ajouterFichiers, statut, zone, !optionsSetup.firstApp);

        const selectionIPA = [];
        let fichier;
        let infos;
        let apps = [];
        let occupe = false;
        let etatInstallation = "";
        let chargement = 0;
        let inspectionsEnCours = false;
        const profil = globalThis.sideRelayProfileChoice({ statusChanged: actualiserBouton });
        installation.insertBefore(profil.bloc, renouvellement);
        let cibleProfil;
        function verifierProfil() {
            const cible = infos && globalThis.sideRelayCatalogue.comparison(infos, apps, appareil.value, compte.value).target;
            if ((cible?.id ?? null) !== cibleProfil) {
                cibleProfil = cible?.id ?? null;
                profil.input.checked = Boolean(cible?.useMainProfile);
            }
            void profil.check(infos, compte.value);
        }
        compte.addEventListener("change", verifierProfil);
        appareil.addEventListener("change", verifierProfil);
        function actualiserBouton() {
            const titre = etatInstallation === "installing" ? "Installing..." : etatInstallation === "installed" ? "Installed"
                : profil.pending ? "Checking…" : profil.blocked ? "App ID Limit" : "Install";
            if (installer.textContent !== titre) installer.textContent = titre;
            installer.dataset.installState = etatInstallation;
            installer.disabled = occupe || etatInstallation === "installed" || !fichier || !appareil.value || !compte.value || profil.pending || profil.blocked;
            if (infos && !occupe && appareil.value && compte.value) {
                const avis = globalThis.sideRelayCatalogue.comparison(infos, apps, appareil.value, compte.value);
                comparaison.textContent = avis.text;
                comparaison.classList.toggle("sr-app-issue", Boolean(avis.warning));
            }
        }
        async function destinationChangee() {
            etatInstallation = "";
            installation.hidden = false;
            statut.textContent = "";
            if (!fichier) return;
            const tentative = chargement;
            appareil.replaceChildren();
            compte.replaceChildren();
            comparaison.textContent = "";
            actualiserBouton();
            const target = "iPhone or iPad";
            libelleAppareil.textContent = "iPhone or iPad";
            statut.textContent = "Loading devices and Apple Accounts…";
            const courant = () => tentative === chargement && zone.isConnected;
            try {
                const [disponibles, comptes, installees] = await Promise.all([
                    requete("list_devices"), requete("list_accounts"), globalThis.sideRelayCatalogue.installedApps(),
                ]);
                if (!courant()) return;
                apps = installees;
                const appareils = disponibles;
                options(appareil, appareils, "name", `Choose an ${target}…`);
                options(compte, comptes, "apple_id", "Choose an Apple Account…");
                verifierProfil();
                statut.replaceChildren(
                    ...(!appareils.length ? [lien("Pair an iPhone or iPad", "/devices")] : []),
                    ...(!appareils.length && !comptes.length ? [" · "] : []),
                    ...(!comptes.length ? [lien("Connect an Apple Account", "/accounts")] : []),
                );
                actualiserBouton();
            } catch {
                if (courant()) statut.textContent = "Could not load devices or Apple Accounts.";
            }
        }
        function statutActivite(texte = "") {
            statut.replaceChildren(...(texte ? [`${texte} `] : []), lien("Open Activity", "/queue"));
        }

        function afficherSelection() {
            ++chargement;
            etatInstallation = "";
            const seul = selectionIPA.length === 1 ? selectionIPA[0] : undefined;
            const premierFichier = seul?.fichier;
            fichier = undefined;
            infos = undefined;
            cibleProfil = undefined;
            void profil.check(null, "", { reset: true });
            apps = [];
            apercu.replaceChildren();
            appareil.replaceChildren();
            compte.replaceChildren();
            comparaison.textContent = "";
            comparaison.classList.remove("sr-app-issue");
            formulaire.hidden = true;
            if (!selectionIPA.length) {
                conserver.checked = true;
            }
            const nombre = selectionIPA.length;
            annuler.hidden = nombre === 0;
            depot.hidden = optionsSetup.firstApp || nombre === 0;
            choisir.textContent = nombre ? "Add IPAs…" : "Choose IPA…";
            nomFichier.textContent = premierFichier?.name ?? (nombre ? `${nombre} IPAs selected` : "Drop an IPA here");
            statut.textContent = "";
            actualiserBouton();
            lot.hidden = nombre < 2;
            liste.replaceChildren();
            revoir.disabled = occupe || selectionIPA.some(item => !item.infos);
            if (!lot.hidden) {
                for (const item of selectionIPA) {
                    const ligne = element("li");
                    const nom = element("span", item.fichier.name);
                    const etat = element("small", item.erreur || (item.infos ? "" : "Checking…"));
                    const retirer = element("button", "Remove", "btn btn-secondary");
                    retirer.type = "button";
                    retirer.disabled = occupe;
                    retirer.setAttribute("aria-label", `Remove ${item.fichier.name} from batch`);
                    retirer.addEventListener("click", e => {
                        if (!e.isTrusted || occupe) return;
                        const index = selectionIPA.indexOf(item);
                        if (index < 0) return;
                        selectionIPA.splice(index, 1);
                        item.controle.abort();
                        afficherSelection();
                        const suivant = liste.children[Math.min(index, liste.children.length - 1)]?.querySelector("button");
                        (lot.hidden ? choisir : suivant ?? choisir).focus({ preventScroll: true });
                    });
                    const fichierEtEtat = element("div");
                    fichierEtEtat.append(nom);
                    if (etat.textContent) fichierEtEtat.append(etat);
                    ligne.append(fichierEtEtat, retirer);
                    liste.append(ligne);
                }
                return;
            }
            if (!seul) return;
            if (!seul.infos) {
                statut.textContent = seul.erreur || "Checking the IPA…";
                return;
            }
            fichier = seul.fichier;
            infos = seul.infos;
            apercu.replaceChildren(globalThis.sideRelayCatalogue.packageDetails(infos));
            formulaire.hidden = false;
            void destinationChangee();
        }

        function viderSelection() {
            for (const item of selectionIPA.splice(0)) item.controle.abort();
            afficherSelection();
        }

        function ajouterFichiers(fichiers) {
            if (occupe) { statut.textContent = "Wait for the current operation to finish."; return; }
            if (optionsSetup.firstApp || etatInstallation === "installed") viderSelection();
            const ajoutes = [];
            for (const fichier of (optionsSetup.firstApp ? fichiers.slice(0, 1) : fichiers)) {
                if (selectionIPA.some(item => item.fichier.name === fichier.name &&
                    item.fichier.size === fichier.size && item.fichier.lastModified === fichier.lastModified)) continue;
                if (selectionIPA.length === 32) break;
                const item = { fichier, controle: new AbortController() };
                selectionIPA.push(item);
                ajoutes.push(item);
            }
            if (ajoutes.length) {
                afficherSelection();
                void inspecterSelection();
            }
            if (selectionIPA.length === 32) statut.textContent = "A batch can contain up to 32 IPAs.";
            else if (!ajoutes.length) statut.textContent = "This selection already contains those IPAs.";
        }

        async function inspecterSelection() {
            if (inspectionsEnCours) return;
            inspectionsEnCours = true;
            try {
                let item;
                while (zone.isConnected && (item = selectionIPA.find(ligne => !ligne.infos && !ligne.erreur))) {
                    await inspecter(item);
                }
            } finally {
                inspectionsEnCours = false;
            }
        }

        async function inspecter(item) {
            const { fichier, controle } = item;
            try {
                const signature = new Uint8Array(await fichier.slice(0, 4).arrayBuffer());
                if (controle.signal.aborted) return;
                if (!/\.ipa$/i.test(fichier.name) || signature.join() !== "80,75,3,4") {
                    throw new Error("Choose a valid .ipa file.");
                }
                item.infos = await globalThis.sideRelayCatalogue.upload("inspect", fichier, controle.signal);
            } catch (error) {
                item.erreur = globalThis.sideRelayCatalogue.readableError(error, "Could not read the IPA.");
            }
            if (selectionIPA.includes(item) && zone.isConnected) afficherSelection();
        }

        async function ouvrirLot() {
            if (occupe || revoir.disabled || selectionIPA.length < 2) return;
            const elements = [...selectionIPA];
            await revoirLot(elements.map(item => item.infos), {
                async archive(progression) {
                    const paquets = [];
                    for (const [index, item] of elements.entries()) {
                        progression(`Preparing IPA ${index + 1} of ${elements.length}…`);
                        item.paquet ??= await globalThis.sideRelayCatalogue.upload("import", item.fichier);
                        paquets.push(item.paquet);
                    }
                    progression("Queuing batch…");
                    return paquets;
                },
                onStarted() {
                    viderSelection();
                    void actualiser();
                },
            });
        }

        async function installerIPA() {
            if (installer.disabled || occupe) return;
            const profilPrincipal = profil.selected;
            occupe = true;
            etatInstallation = "installing";
            profil.enabled = false;
            choisir.disabled = annuler.disabled = appareil.disabled = compte.disabled = conserver.disabled = true;
            actualiserBouton();
            statut.textContent = "Reading IPA…";
            let transmis = false;
            try {
                const ipa = await lireIPA(fichier);
                if (!zone.isConnected) return;
                statut.textContent = "Queuing installation…";
                transmis = true;
                const job = await requete("install_ipa", {
                    device_id: appareil.value,
                    account_id: compte.value,
                    ipa_bytes_b64: ipa,
                    store: String(conserver.checked),
                    use_main_profile: String(profilPrincipal),
                }, AbortSignal.timeout(120000));
                if (typeof job !== "string" || !job) throw new Error("No installation job");
                await optionsSetup.onQueued?.(job);
                statutActivite("Installation queued.");
                void actualiser();
                const etat = await suivreJob(job, () => zone.isConnected, courant => {
                    statutActivite(courant.status === "running" ? "" : "Installation queued.");
                });
                if (!zone.isConnected) return;
                if (etat?.status === "done") {
                    etatInstallation = "installed";
                    statut.textContent = "";
                    void actualiser();
                } else if (["failed", "cancelled", "canceled"].includes(etat?.status)) {
                    statutActivite(etat.status === "failed" ? messageErreur(etat.error, "Installation failed.") : "Installation was cancelled.");
                    void actualiser();
                } else {
                    viderSelection();
                    statutActivite("Installation is still in progress.");
                }
            } catch (erreur) {
                if (!zone.isConnected) return;
                if (erreur.http === 413) statut.textContent = "This IPA is too large for TailscaleRelay.";
                else if (typeErreur(erreur.message) === "pairing-unreachable") statut.textContent = messageErreur(erreur.message);
                else if (transmis && erreur.http && erreur.http < 500) {
                    statutActivite(messageErreur(erreur.message, "Could not queue the installation. Check the selection and try again."));
                } else if (transmis) {
                    viderSelection();
                    statutActivite("Could not confirm the installation.");
                } else statut.textContent = "Could not read this IPA. Choose the file again.";
            } finally {
                occupe = false;
                if (etatInstallation === "installing") etatInstallation = "";
                profil.enabled = true;
                choisir.disabled = annuler.disabled = appareil.disabled = compte.disabled = conserver.disabled = false;
                actualiserBouton();
            }
        }
    };

})();
