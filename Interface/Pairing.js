(() => {
    if (location.origin !== "http://127.0.0.1:18784" && !globalThis.tailscaleRelayWebBridge) return;
    const bridge = globalThis.tailscaleRelayWebBridge ?? window.webkit.messageHandlers.signatureCompte;
    const request = (action, valeurs = {}) => bridge.postMessage({ action, ...valeurs });
    const progression = {
        starting: ["Starting pairing…", ""],
        usbConnect: ["Connecting by USB…", "Keep the iPhone unlocked. Tap Trust if the iPhone asks."],
        usbApprove: ["Waiting for your iPhone…", "Tap Trust on the iPhone and enter its passcode if asked."],
        usbConfirm: ["Confirming pairing…", "Keep the iPhone unlocked and connected."],
        wifiWait: ["Waiting for your iPhone…", "On the iPhone, open Settings → Privacy & Security → Developer Mode and select TailscaleRelay. Both devices must be on the same network."],
        wifiConnected: ["iPhone connected", "Getting the pairing code…"],
        wifiCode: ["Enter this code on your iPhone", "Use the code in the pairing prompt on your iPhone."],
        verifying: ["Verifying the connection…", "Keep the iPhone unlocked until TailscaleRelay confirms it was added."],
    };
    const erreurs = {
        usbDisconnected: ["iPhone disconnected", "Reconnect the USB cable, unlock the iPhone, then try again."],
        usbUnavailable: ["Could not connect over USB", "Reconnect the cable. Keep the iPhone unlocked and tap Trust if prompted."],
        usbTrust: ["TailscaleRelay couldn’t use USB pairing", "Unlock the iPhone, reconnect USB and tap Trust if prompted. Then try again."],
        usbUnsupported: ["Remote pairing is unavailable over USB", "This requires iOS 17.4 or later. On your iPhone, go to Settings → Privacy & Security → Developer Mode, turn it on, then restart and confirm."],
        usbApprovalFailed: ["The iPhone didn’t confirm pairing", "Keep the screen unlocked and accept the Trust prompt if it appears."],
        wifiUnavailable: ["Could not start Wi-Fi pairing", "Check that TailscaleRelay has Local Network access in System Settings and that both devices are on the same network."],
        wifiNoNetwork: ["TailscaleRelay has no local network connection", "Connect this host to the same network as the iPhone, then try again."],
        wifiApprovalFailed: ["The code was not confirmed", "Start again, select TailscaleRelay on your iPhone and enter the new code."],
        timedOut: ["Pairing timed out", "Unlock the iPhone and try again. For Wi-Fi, select TailscaleRelay under Developer Mode when it appears."],
        invalidSelection: ["Choose a valid iPhone address", "Select an available connection or enter its IPv4 address."],
        verifyFailed: ["Paired. Connection check failed.", "Keep the iPhone unlocked. Check the selected connection and retry here. You don’t need a new pairing code."],
        unreachable: ["Paired. The iPhone isn’t reachable.", "Check that Tailscale is connected on the iPhone, or choose its local network address if both devices are on the same network."],
        recordRejected: ["The selected iPhone didn’t accept this pairing", "Select the address of the iPhone you just paired, then retry the connection."],
        tunnelFailed: ["Paired. Couldn’t open the installation connection.", "Keep the iPhone unlocked and connected to the selected network, then retry."],
        addressRequired: ["Paired. Choose an address to finish.", "Select the iPhone’s Tailscale or local network address, then retry the connection."],
        startFailed: ["TailscaleRelay couldn’t complete pairing", "Try again. If this keeps happening, quit and reopen TailscaleRelay."],
    };

    function node(tag, text, className) {
        const e = document.createElement(tag);
        if (text) e.textContent = text;
        if (className) e.className = className;
        return e;
    }

    function button(text, action, primary = false) {
        const b = node("button", text, `btn ${primary ? "btn-primary" : "btn-secondary"}`);
        b.type = "button";
        b.addEventListener("click", event => { if (event.isTrusted) void action(); });
        return b;
    }

    function option(text, value) {
        const o = node("option", text);
        o.value = value;
        return o;
    }

    async function open({ mode, device, addresses, address, connection }) {
        if (document.querySelector(".sr-pair-dialog[open]")) return;
        const boite = node("dialog", "", "sr-pair-dialog");
        const name = device?.name;
        const title = node("h2", name ? `Pair ${nom}` : "Pair an iPhone");
        title.id = "sr-pair-title";
        boite.setAttribute("aria-labelledby", title.id);
        const intro = node("p", mode === "usb"
            ? "Keep the iPhone plugged in and unlocked. Tap Trust if it asks."
            : "Wi-Fi pairing requires iOS 27 or later. Keep the iPhone unlocked and on the same network as TailscaleRelay.", "sr-pair-intro");
        const section = node("div", "", "sr-pair-connection");
        const label = node("label", "Connection after pairing", "form-field");
        const choix = node("select");
        choix.required = true;
        choix.append(option("Select your iPhone…", ""));
        const text = node("p", "", "sr-pair-hint");
        const field = node("input");
        field.type = "text";
        field.inputMode = "decimal";
        field.placeholder = "iPhone’s IPv4 address";
        field.setAttribute("aria-label", "iPhone’s IPv4 address");
        field.autocomplete = "off";
        const manuel = "manual";
        const local = "wifi-source";
        const config = new Map(addresses.map(e => [e.address, e]));
        const ordre = connection === "tailscale" ? ["tailscale", "wifi"] : ["wifi", "tailscale"];
        for (const source of ordre) {
            const texteMode = source === "tailscale" ? "Tailscale" : "Local network";
            for (const a of config.values()) {
                if (a.source === source) choix.append(option(`${texteMode} · ${a.name} · ${a.address}`, a.address));
            }
            if (source === "wifi" && mode === "wifi") choix.append(option("Local network · use the address from pairing", local));
        }
        choix.append(option("Enter an IP address manually…", manuel));
        const preferees = addresses.filter(a => a.source === ordre[0]);
        if (address && config.has(address)) choix.value = address;
        else if (mode === "usb" && new Set(addresses.map(a => a.name?.replace(/[^a-z0-9]/gi, "").toLowerCase())).size > 1) choix.value = "";
        else if (preferees.length === 1) choix.value = preferees[0].address;
        else if (addresses.length === 1) choix.value = addresses[0].address;
        else if (mode === "wifi" && !addresses.length) choix.value = local;
        label.append(choix);
        section.append(label, field, text);
        const simplified = document.createElement("input");
        simplified.type = "checkbox";
        if (mode === "usb") {
            const option = node("label", "", "sr-app-ipa-refresh");
            option.append(simplified, "Try simplified USB pairing (Beta)");
            section.append(option);
        }
        function expliquer() {
            field.hidden = choix.value !== manuel;
            const source = config.get(choix.value)?.source;
            text.textContent = source === "tailscale"
                ? "For installs away from home. Keep Tailscale connected on your iPhone."
                : source === "wifi" || choix.value === local
                    ? "For installs on this local network."
                    : choix.value === manuel ? "Enter the iPhone’s IPv4 address."
                    : connection === "tailscale" && !preferees.length
                        ? "No Tailscale address found. Connect Tailscale on the iPhone, or select a local connection."
                        : mode === "usb" && !addresses.length
                            ? "Keep the iPhone on the same local network as TailscaleRelay or connect Tailscale. Scan again to find its address."
                            : "Choose the connection for the iPhone you’re pairing.";
        }
        choix.addEventListener("change", expliquer);
        expliquer();

        const result = node("div", "", "sr-pair-result");
        result.setAttribute("role", "status");
        result.tabIndex = -1;
        const state = node("h3");
        const message = node("p");
        const pin = node("output", "", "sr-pair-code");
        pin.setAttribute("aria-label", "Pairing code");
        result.append(state, pin, message);
        result.hidden = true;
        pin.hidden = true;
        let minuterie;
        let fermeture = false;
        let dernierEtat = "";
        const actions = node("div", "", "sr-pair-actions");
        const quitter = button("Cancel", close);
        const commencer = button(mode === "usb" ? "Pair via USB" : "Start Wi-Fi Pairing", () => lancer(false), true);
        const resume = button("Try Again", () => lancer(false), true);
        const verify = button("Retry Connection", () => lancer(true), true);
        const finish = button("Done", async () => {
            await close();
            location.reload();
        }, true);
        resume.hidden = verify.hidden = finish.hidden = true;
        actions.append(quitter, commencer, resume, verify, finish);
        boite.append(title, intro, section, result, actions);
        document.body.append(boite);
        boite.addEventListener("cancel", event => {
            event.preventDefault();
            if (!quitter.hidden && !quitter.disabled) void close();
        });
        boite.showModal();

        async function close() {
            if (fermeture) return;
            fermeture = true;
            clearTimeout(minuterie);
            quitter.disabled = true;
            try { await request("closePairing"); }
            catch { /* The helper stops if the app closes, and has its own timeout. */ }
            boite.close();
            boite.remove();
        }

        function show(data) {
            if (fermeture || !boite.isConnected) return;
            const stage = data?.stage;
            if (stage === dernierEtat) return;
            dernierEtat = stage;
            const enCours = Object.hasOwn(progression, stage);
            const succes = stage === "added" || stage === "alreadyAdded";
            const avecCle = ["verifyFailed", "addressRequired", "unreachable", "recordRejected", "tunnelFailed"].includes(stage);
            const messages = succes
                ? [stage === "added" ? "iPhone added" : "iPhone already added", "You’ll find it under My Devices."]
                : progression[stage] || erreurs[stage] || erreurs.startFailed;
            result.hidden = false;
            result.dataset.state = enCours ? "working" : succes ? "success" : "error";
            state.textContent = messages[0];
            message.textContent = messages[1];
            pin.hidden = stage !== "wifiCode";
            pin.textContent = stage === "wifiCode" ? data.code : "";
            section.hidden = enCours || succes;
            intro.hidden = enCours || succes;
            quitter.hidden = succes || stage === "verifying";
            quitter.textContent = enCours ? "Cancel" : "Close";
            commencer.hidden = true;
            resume.hidden = enCours || succes || avecCle;
            verify.hidden = !avecCle;
            finish.hidden = !succes;
            if (succes) finish.focus();
            else if (!enCours) (avecCle ? verify : resume).focus();
            else if (stage === "verifying") result.focus();
        }

        async function suivre() {
            try {
                const state = await request("pairingStatus");
                if (fermeture) return;
                show(state);
                if (Object.hasOwn(progression, state.stage)) minuterie = setTimeout(suivre, 450);
            } catch { show({ stage: "startFailed" }); }
        }

        async function lancer(reessai) {
            if (!choix.reportValidity()) return;
            const address = choix.value === local ? "" : choix.value === manuel ? field.value.trim() : choix.value;
            if (choix.value === manuel && !address) {
                field.setCustomValidity("Enter the iPhone’s IPv4 address.");
                field.reportValidity();
                field.setCustomValidity("");
                field.focus();
                return;
            }
            commencer.disabled = resume.disabled = verify.disabled = true;
            show({ stage: reessai ? "verifying" : "starting" });
            try {
                const state = await request(reessai ? "retryPairing" : "startPairing", {
                    address, mode, device: device?.id || "", simplifiedUSB: simplified.checked ? "1" : "0",
                });
                if (fermeture) return;
                show(state);
                if (Object.hasOwn(progression, state.stage)) minuterie = setTimeout(suivre, 350);
            } catch { show({ stage: "startFailed" }); }
            finally { commencer.disabled = resume.disabled = verify.disabled = false; }
        }
    }

    globalThis.tailscaleRelayPair = open;
})();
