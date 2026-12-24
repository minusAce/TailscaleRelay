(() => {
    if (location.origin !== "http://127.0.0.1:18784" && !globalThis.tailscaleRelayWebBridge) return;
    const bridge = globalThis.tailscaleRelayWebBridge ?? window.webkit.messageHandlers.signatureCompte;
    const request = (action, values = {}) => bridge.postMessage({ action, ...values });
    const progression = {
        starting: ["Starting pairing…", ""],
        usbConnect: ["Connecting by USB…", "Keep the iPhone unlocked. Tap Trust if the iPhone asks."],
        usbApprove: ["Waiting for your iPhone…", "Tap Trust on the iPhone and enter its passcode if asked."],
        usbConfirm: ["Confirming pairing…", "Keep the iPhone unlocked and connected."],
        wifiWait: ["Waiting for your iPhone…", "On the iPhone, open Settings → Privacy & Security → Developer Mode and select TailscaleRelay. Both devices must be on the same local network."],
        wifiConnected: ["iPhone connected", "Getting the pairing code…"],
        wifiCode: ["Enter this code on your iPhone", "Use the code in the pairing prompt on your iPhone."],
        verifying: ["Finishing pairing…", "Connecting to your iPhone and verifying the pairing. Keep it unlocked."],
    };
    const errors = {
        usbDisconnected: ["iPhone disconnected", "Reconnect the USB cable, unlock the iPhone, then try again."],
        usbUnavailable: ["Could not connect over USB", "Reconnect the cable. Keep the iPhone unlocked and tap Trust if prompted."],
        usbTrust: ["TailscaleRelay couldn’t use USB pairing", "Unlock the iPhone, reconnect USB and tap Trust if prompted. Then try again."],
        usbUnsupported: ["Remote pairing is unavailable over USB", "This requires iOS 17.4 or later. On your iPhone, go to Settings → Privacy & Security → Developer Mode, turn it on, then restart and confirm."],
        usbApprovalFailed: ["The iPhone didn’t confirm pairing", "Keep the screen unlocked and accept the Trust prompt if it appears."],
        wifiUnavailable: ["Could not start Wi-Fi pairing", "Check that TailscaleRelay has Local Network access and that both devices are on the same network."],
        wifiNoNetwork: ["TailscaleRelay has no local network connection", "Connect this host to the same network as the iPhone, then try again."],
        wifiApprovalFailed: ["The code was not confirmed", "Start again, select TailscaleRelay on your iPhone and enter the new code."],
        timedOut: ["Pairing timed out", "Unlock the iPhone and try again. For Wi-Fi, select TailscaleRelay under Developer Mode when it appears."],
        invalidSelection: ["Choose a valid iPhone address", "Select an available connection or enter its IPv4 address (for example, 100.x.y.z)."],
        verifyFailed: ["Paired. Connection check failed.", "Keep the iPhone unlocked. Check the address below and click Retry Connection. You don’t need a new pairing code."],
        portRefused: ["Paired. Port 49152 was refused.", "Toggle Tailscale or Airplane Mode off and back on on your iPhone, then retry. If that doesn’t work, reboot the iPhone."],
        unreachable: ["Paired. The iPhone isn’t reachable at that address.", "Check that Tailscale is connected on the iPhone and that the IPv4 address is correct, or choose the local network address to finish on LAN."],
        recordRejected: ["The selected iPhone didn’t accept this pairing", "Enter the address of the iPhone you just paired, then retry."],
        tunnelFailed: ["Paired. Couldn’t open the installation connection.", "Keep the iPhone unlocked and connected to Tailscale or local Wi-Fi, then retry."],
        addressRequired: ["Paired. Choose an address to finish.", "Enter the iPhone’s Tailscale IPv4 address (or select its local network address) to finish."],
        startFailed: ["TailscaleRelay couldn’t complete pairing", "Try again. If this keeps happening, check the TailscaleRelay logs."],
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

    function isValidIpv4(value) {
        const parts = value.split(".");
        if (parts.length !== 4) return false;
        return parts.every(part => /^\d{1,3}$/.test(part) && Number(part) >= 0 && Number(part) <= 255) && value !== "0.0.0.0";
    }

    async function open({ mode, device, addresses = [], address }) {
        if (document.querySelector(".sr-pair-dialog[open]")) return;
        const dialog = node("dialog", "", "sr-pair-dialog");
        const name = device?.name;
        const step1Title = name ? `Step 1: Pair ${name}` : "Step 1: Pair on Local Network";
        const title = node("h2", step1Title);
        title.id = "sr-pair-title";
        dialog.setAttribute("aria-labelledby", title.id);

        const intro = node("p", mode === "usb"
            ? "Keep the iPhone plugged in and unlocked. Tap Trust if prompted. Once paired, you’ll enter its Tailscale IP in the next step."
            : "Wi-Fi pairing requires iOS 27 or later. Keep the iPhone unlocked on the same local Wi-Fi network as TailscaleRelay. Once paired, you’ll enter its Tailscale IP in the next step.", "sr-pair-intro");

        const simplifiedWrap = node("label", "", "sr-app-ipa-refresh");
        const simplified = document.createElement("input");
        simplified.type = "checkbox";
        if (mode === "usb") {
            simplifiedWrap.append(simplified, "Try simplified USB pairing (Beta)");
        } else {
            simplifiedWrap.hidden = true;
        }

        // Step 2: Connection / Tailscale IP selector (shown only after local pairing succeeds)
        const section = node("div", "", "sr-pair-connection");
        section.hidden = true;
        const label = node("label", "iPhone address for future connections", "form-field");
        const select = node("select");
        select.required = true;
        const hint = node("p", "", "sr-pair-hint");
        const field = node("input");
        field.type = "text";
        field.inputMode = "decimal";
        field.placeholder = "Tailscale IPv4 address (e.g. 100.x.y.z)";
        field.setAttribute("aria-label", "iPhone’s Tailscale IPv4 address");
        field.autocomplete = "off";

        const manualValue = "manual";
        const localValue = "wifi-source";
        let config = new Map();
        let peerAddress = null;

        function populateAddresses(detectedPeer) {
            peerAddress = detectedPeer || peerAddress;
            const prev = select.value;
            select.replaceChildren();
            config = new Map(addresses.map(e => [e.address, e]));

            const tailscaleAddrs = [];
            const wifiAddrs = [];
            for (const a of config.values()) {
                if (a.source === "tailscale") tailscaleAddrs.push(a);
                else if (a.source === "wifi") wifiAddrs.push(a);
            }

            select.append(option("Enter Tailscale IP manually…", manualValue));
            for (const a of tailscaleAddrs) {
                select.append(option(`Tailscale · ${a.name} · ${a.address}`, a.address));
            }
            if (mode === "wifi") {
                const localLabel = peerAddress
                    ? `Local network · ${peerAddress} (from pairing)`
                    : "Local network · use the address from pairing";
                select.append(option(localLabel, localValue));
            }
            for (const a of wifiAddrs) {
                if (a.address !== peerAddress) {
                    select.append(option(`Local network · ${a.name} · ${a.address}`, a.address));
                }
            }

            if (prev && [...select.options].some(o => o.value === prev)) {
                select.value = prev;
            } else if (address && config.get(address)?.source === "tailscale") {
                select.value = address;
            } else if (tailscaleAddrs.length === 1) {
                select.value = tailscaleAddrs[0].address;
            } else {
                select.value = manualValue;
            }
            updateHint();
        }

        function updateHint() {
            field.hidden = select.value !== manualValue;
            const source = config.get(select.value)?.source;
            hint.textContent = source === "tailscale"
                ? "For remote installs and auto-refresh over Tailscale."
                : select.value === manualValue
                    ? "Open the Tailscale app on your iPhone to copy its 100.x.y.z IPv4 address."
                    : "Uses the local Wi-Fi address instead of Tailscale.";
        }
        select.addEventListener("change", updateHint);
        field.addEventListener("keydown", event => {
            if (event.key === "Enter" && event.isTrusted && !field.hidden) {
                event.preventDefault();
                void run(true);
            }
        });
        label.append(select);
        section.append(label, field, hint);

        const result = node("div", "", "sr-pair-result");
        result.setAttribute("role", "status");
        result.tabIndex = -1;
        const stateHeading = node("h3");
        const message = node("p");
        const pin = node("output", "", "sr-pair-code");
        pin.setAttribute("aria-label", "Pairing code");
        result.append(stateHeading, pin, message);
        result.hidden = true;
        pin.hidden = true;

        let timer;
        let closing = false;
        let lastStage = "";
        let lastPeer = "";
        let hasPairingRecord = false;

        const actions = node("div", "", "sr-pair-actions");
        const cancelBtn = button("Cancel", close);
        const startBtn = button(mode === "usb" ? "Pair via USB" : "Start Wi-Fi Pairing", () => run(false), true);
        const retryPairBtn = button("Try Again", () => run(false), true);
        const finishPairBtn = button("Finish Pairing", () => run(true), true);
        const retryConnBtn = button("Retry Connection", () => run(true), true);
        const doneBtn = button("Done", async () => {
            await close();
            location.reload();
        }, true);
        retryPairBtn.hidden = finishPairBtn.hidden = retryConnBtn.hidden = doneBtn.hidden = true;
        actions.append(cancelBtn, startBtn, retryPairBtn, finishPairBtn, retryConnBtn, doneBtn);
        dialog.append(title, intro, simplifiedWrap, result, section, actions);
        document.body.append(dialog);
        dialog.addEventListener("cancel", event => {
            event.preventDefault();
            if (!cancelBtn.hidden && !cancelBtn.disabled) void close();
        });
        dialog.showModal();

        async function close() {
            if (closing) return;
            closing = true;
            clearTimeout(timer);
            cancelBtn.disabled = true;
            try { await request("closePairing"); }
            catch { /* The helper stops if the app closes, and has its own timeout. */ }
            dialog.close();
            dialog.remove();
        }

        function show(data) {
            if (closing || !dialog.isConnected) return;
            const stage = data?.stage;
            const peer = data?.peerAddress || "";
            if (stage === lastStage && peer === lastPeer) return;
            lastStage = stage;
            lastPeer = peer;

            const working = Object.hasOwn(progression, stage);
            const choosingAddress = stage === "pairedChooseAddress";
            const success = stage === "added" || stage === "alreadyAdded";
            const hasRecordError = ["verifyFailed", "addressRequired", "portRefused", "unreachable", "recordRejected", "tunnelFailed"].includes(stage)
                || (stage === "invalidSelection" && hasPairingRecord);

            if (choosingAddress) {
                hasPairingRecord = true;
                title.textContent = "Step 2: Enter Tailscale IP";
                intro.hidden = true;
                simplifiedWrap.hidden = true;
                populateAddresses(peer);
                section.hidden = false;
                result.hidden = false;
                result.dataset.state = "success";
                stateHeading.textContent = "Paired over local network";
                message.textContent = "Enter your iPhone’s Tailscale IPv4 address below to finish pairing.";
                pin.hidden = true;
                pin.textContent = "";
                cancelBtn.hidden = false;
                cancelBtn.textContent = "Cancel";
                startBtn.hidden = retryPairBtn.hidden = retryConnBtn.hidden = doneBtn.hidden = true;
                finishPairBtn.hidden = false;
                if (select.value === manualValue) field.focus();
                else finishPairBtn.focus();
                return;
            }

            if (hasRecordError) {
                title.textContent = "Step 2: Enter Tailscale IP";
                populateAddresses(peer);
            } else if (!working && !success) {
                title.textContent = step1Title;
            }

            const messages = success
                ? [stage === "added" ? "iPhone added" : "iPhone already added", "You’ll find it under My Devices."]
                : progression[stage] || errors[stage] || errors.startFailed;

            result.hidden = false;
            result.dataset.state = working ? "working" : success ? "success" : "error";
            stateHeading.textContent = messages[0];
            message.textContent = messages[1];
            pin.hidden = stage !== "wifiCode";
            pin.textContent = stage === "wifiCode" ? data.code : "";

            intro.hidden = working || success || hasRecordError;
            simplifiedWrap.hidden = mode !== "usb" || working || success || hasRecordError;
            section.hidden = !hasRecordError;
            cancelBtn.hidden = success || stage === "verifying";
            cancelBtn.textContent = working ? "Cancel" : "Close";
            startBtn.hidden = true;
            finishPairBtn.hidden = true;
            retryPairBtn.hidden = working || success || hasRecordError;
            retryConnBtn.hidden = !hasRecordError;
            doneBtn.hidden = !success;

            if (success) doneBtn.focus();
            else if (hasRecordError) (select.value === manualValue ? field : retryConnBtn).focus();
            else if (!working) retryPairBtn.focus();
            else if (stage === "verifying") result.focus();
        }

        async function poll() {
            try {
                const state = await request("pairingStatus");
                if (closing) return;
                show(state);
                if (Object.hasOwn(progression, state.stage)) timer = setTimeout(poll, 450);
            } catch { show({ stage: "startFailed" }); }
        }

        async function run(isStep2) {
            let target = "";
            if (isStep2) {
                if (!select.reportValidity()) return;
                target = select.value === localValue ? "" : select.value === manualValue ? field.value.trim() : select.value;
                if (select.value === manualValue && !isValidIpv4(target)) {
                    field.setCustomValidity(target ? "Enter a valid IPv4 address (for example, 100.x.y.z)." : "Enter the iPhone’s Tailscale IPv4 address.");
                    field.reportValidity();
                    field.setCustomValidity("");
                    field.focus();
                    return;
                }
            } else {
                hasPairingRecord = false;
            }
            startBtn.disabled = retryPairBtn.disabled = finishPairBtn.disabled = retryConnBtn.disabled = true;
            show({ stage: isStep2 ? "verifying" : "starting" });
            try {
                const state = await request(isStep2 ? "retryPairing" : "startPairing", {
                    address: target,
                    mode,
                    device: device?.id || "",
                    simplifiedUSB: simplified.checked ? "1" : "0",
                });
                if (closing) return;
                show(state);
                if (Object.hasOwn(progression, state.stage)) timer = setTimeout(poll, 350);
            } catch { show({ stage: "startFailed" }); }
            finally {
                startBtn.disabled = retryPairBtn.disabled = finishPairBtn.disabled = retryConnBtn.disabled = false;
            }
        }
    }

    globalThis.tailscaleRelayPair = open;
})();
