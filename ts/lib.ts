interface Window {
    ManagedMediaSource: any;
}

enum LogLevel {
    ERROR = 0,
    WARN,
    INFO,
    DEBUG,
    TRACE,
}

let log_pre: HTMLPreElement;
let log_level: LogLevel = LogLevel.ERROR;
let no_log_messages: boolean = true;
let log_socket_ref: WebSocket = null;
let currentSocket: WebSocket = null;
let pointerHandlerInst: PointerHandler = null;
let keyboardHandlerInst: KeyboardHandler = null;
let latchedMods: string[] = [];
let hudByteTotal = 0;
let gestureReleaseHook: (() => void) = null;
let log_forward_recent: Map<string, number> = new Map();

function forwardClientLog(msg: string) {
    if (!log_socket_ref || log_socket_ref.readyState !== WebSocket.OPEN)
        return;
    // Never queue diagnostic logs ahead of real-time pen input on the WebSocket.
    if (log_socket_ref.bufferedAmount > 32768)
        return;
    let now = Date.now();
    let last = log_forward_recent.get(msg) || 0;
    if (now - last < 2000)
        return;
    log_forward_recent.set(msg, now);
    try {
        log_socket_ref.send(JSON.stringify({ "ClientLog": msg }));
    } catch (_) { }
}

let fps_out: HTMLOutputElement;
let frame_count = 0;
let last_fps_calc: number = performance.now();

let check_video: HTMLInputElement;

function run(level: string) {
    window.onload = () => {
        log_pre = document.getElementById("log") as HTMLPreElement;
        log_pre.textContent = "";
        log_level = LogLevel[level];
        fps_out = document.getElementById("fps") as HTMLOutputElement;
        check_video = document.getElementById("enable_video") as HTMLInputElement;
        window.addEventListener("error", (e: ErrorEvent | Event | UIEvent) => {
            if ((e as ErrorEvent).error) {
                let err = e as ErrorEvent;
                log(LogLevel.ERROR, err.filename + ":L" + err.lineno + ":" + err.colno + ": " + err.message + " Error object: " + JSON.stringify(err.error));
            } else if ((e as Event | UIEvent).target) {
                let ev = e as Event;
                let src = (e.target as any).src;
                if (ev.target instanceof HTMLVideoElement) {
                    // Ignore stale resource error events from previous/revoked blob streams.
                    if (!(ev.target as HTMLVideoElement).error)
                        return false;
                    log(LogLevel.ERROR, "视频解码失败（code=" + (ev.target as HTMLVideoElement).error!.code + "）：可切换编码格式或降低分辨率后重试");
                }
                else
                    log(LogLevel.ERROR, "Failed to obtain resource, target: " + ev.target + " type: " + ev.type + " src: " + src + " Error object: " + JSON.stringify(ev));
            } else {
                log(LogLevel.WARN, "Got unknown event: " + JSON.stringify(e));
            }
            return false;
        }, true)
        init();
    };
}

function log(level: LogLevel, msg: string) {
    // Forward only WARN/ERROR diagnostics (never INFO) so input WebSocket stays lightweight.
    if (level >= LogLevel.WARN)
        forwardClientLog(LogLevel[level] + ": " + msg);
    if (level > log_level)
        return;

    if (level == LogLevel.TRACE)
        console.trace(msg);
    else if (level == LogLevel.DEBUG)
        console.debug(msg);
    else if (level == LogLevel.INFO)
        console.info(msg);
    else if (level == LogLevel.WARN)
        console.warn(msg);
    else if (level == LogLevel.ERROR)
        console.error(msg);

    if (no_log_messages) {
        no_log_messages = false;
        document.getElementById("log_section").classList.remove("hide");
    }
    log_pre.textContent += LogLevel[level] + ": " + msg + "\n";
}

function frame_rate_scale(x: number) {
    return Math.pow(x / 100, 1.5);
}

function frame_rate_scale_inv(x: number) {
    return 100 * Math.pow(x, 2 / 3);
}


// Numeric preset: 0 = native (capped at 4K without upscaling on server), 1920/1280/2560 = 16:9 box limits.
// Server computes min(maxW/w, maxH/h) and preserves source aspect ratio, never stretching.
function wsSendSafe(sock: WebSocket, payload: string): boolean {
    if (!sock || sock.readyState !== WebSocket.OPEN)
        return false;
    try {
        sock.send(payload);
        return true;
    } catch (_) {
        return false;
    }
}

// Exponential backoff with a 15s ceiling (pure for Node unit testing).
function reconnectBackoffDelayMs(attempt: number): number {
    if (!isFinite(attempt) || attempt < 0)
        attempt = 0;
    return Math.min(15000, Math.round(1000 * Math.pow(1.8, attempt)));
}

// Pure two-pointer pinch and pan delta computation.
function computePinchPan(prev: { cx: number, cy: number, dist: number }, next: { cx: number, cy: number, dist: number }) {
    return {
        scale: prev.dist > 0 ? next.dist / prev.dist : 1,
        dx: next.cx - prev.cx,
        dy: next.cy - prev.cy,
    };
}

// Modifiers already physically held by toolbar latch should not be pressed/released again by type_char.
function shortcutModifierFlags(spec: { ctrl?: boolean, shift?: boolean, alt?: boolean }, latched: string[]) {
    return {
        ctrl: !!spec.ctrl && latched.indexOf("Ctrl") < 0,
        shift: !!spec.shift && latched.indexOf("Shift") < 0,
        alt: !!spec.alt && latched.indexOf("Alt") < 0,
    };
}

function calc_max_video_resolution(preset: number) {
    switch (preset) {
        case 0: return [3840, 2160];
        case 1280: return [1280, 720];
        case 2560: return [2560, 1440];
        case 1920:
        default: return [1920, 1080];
    }
}

function resolutionPresetBoxText(preset: number) {
    if (preset === 0) return "原生";
    let [w, h] = calc_max_video_resolution(preset);
    return w + "×" + h;
}

function formatAspectRatio(w: number, h: number): string {
    if (!w || !h) return "--";
    let a = w, b = h;
    while (b !== 0) { let t = a % b; a = b; b = t; }
    let g = a || 1;
    if (w / g <= 64 && h / g <= 64)
        return `${w / g}:${h / g}`;
    return (w / h).toFixed(2) + ":1";
}

function fresh_canvas() {
    let canvas_old = document.getElementById("canvas");
    let canvas = document.createElement("canvas");
    canvas.id = canvas_old.id;
    canvas_old.classList.forEach((cls) => canvas.classList.add(cls));
    canvas_old.replaceWith(canvas);
    return canvas;
}

class Rect {
    x: number;
    y: number;
    w: number;
    h: number;
}

class CustomInputAreas {
    mouse: Rect;
    touch: Rect;
    pen: Rect;
}

class Settings {
    webSocket: WebSocket;
    checks: Map<string, HTMLInputElement>;
    capturable_select: HTMLSelectElement;
    frame_rate_input: HTMLInputElement;
    frame_rate_output: HTMLOutputElement;
    scale_video_input: HTMLSelectElement;
    scale_video_output: HTMLOutputElement;
    codec_family_input: HTMLSelectElement;
    bitrate_select: HTMLSelectElement;
    range_min_pressure: HTMLInputElement;
    pressure_curve_input: HTMLSelectElement;
    pressure_gamma_input: HTMLInputElement;
    pressure_gamma_output: HTMLOutputElement;
    check_aggressive_seek: HTMLInputElement;
    client_name_input: HTMLInputElement;
    visible: boolean;
    custom_input_areas: CustomInputAreas;
    settings: HTMLElement;

    constructor(webSocket: WebSocket) {
        this.webSocket = webSocket;
        this.checks = new Map<string, HTMLInputElement>();
        this.capturable_select = document.getElementById("window") as HTMLSelectElement;
        this.frame_rate_input = document.getElementById("frame_rate") as HTMLInputElement;
        this.frame_rate_input.min = frame_rate_scale_inv(0).toString();
        this.frame_rate_input.max = frame_rate_scale_inv(120).toString();
        this.frame_rate_output = this.frame_rate_input.nextElementSibling as HTMLOutputElement;
        this.scale_video_input = document.getElementById("scale_video") as HTMLSelectElement;
        this.scale_video_output = this.scale_video_input.nextElementSibling as HTMLOutputElement;
        this.codec_family_input = document.getElementById("codec_family") as HTMLSelectElement;
        this.bitrate_select = document.getElementById("bitrate_select") as HTMLSelectElement;
        this.range_min_pressure = document.getElementById("min_pressure") as HTMLInputElement;
        this.pressure_curve_input = document.getElementById("pressure_curve") as HTMLSelectElement;
        this.pressure_gamma_input = document.getElementById("pressure_gamma") as HTMLInputElement;
        this.pressure_gamma_output = this.pressure_gamma_input.nextElementSibling as HTMLOutputElement;
        this.pressure_gamma_input.oninput = () => {
            this.pressure_gamma_output.value = Number(this.pressure_gamma_input.value).toFixed(2);
            this.save_settings();
        };
        this.pressure_curve_input.onchange = () => this.save_settings();
        this.client_name_input = document.getElementById("client_name") as HTMLInputElement;
        this.frame_rate_input.oninput = () => {
            this.frame_rate_output.value = Math.round(frame_rate_scale(this.frame_rate_input.valueAsNumber)).toString();
        }
        this.visible = true;

        // Settings UI
        this.settings = document.getElementById("settings");
        this.settings.onclick = (e) => e.stopPropagation();
        let handle = document.getElementById("handle");

        // Settings elements
        this.settings.querySelectorAll("input[type=checkbox]").forEach(
            (elem, _key, _parent) => this.checks.set(elem.id, elem as HTMLInputElement)
        );

        this.load_settings();
        this.updateCodecSupportInfo();

        // event handling
        this.checks.get("pen_palm_rejection").onchange = () => this.save_settings();
        this.checks.get("pen_cursor_show").onchange = () => {
            this.save_settings();
            if (!this.checks.get("pen_cursor_show").checked) {
                let el = document.getElementById("pen_cursor");
                if (el) el.style.display = "none";
            }
        };

        // client only
        handle.onclick = () => { this.toggle() };
        this.checks.get("lefty").onchange = (e) => {
            if ((e.target as HTMLInputElement).checked)
                this.settings.classList.add("lefty");
            else
                this.settings.classList.remove("lefty");
            this.save_settings();
        }

        document.getElementById("vanish").onclick = () => {
            this.settings.classList.add("vanish");
        }

        this.checks.get("stretch").onchange = () => {
            stretch_video();
            this.save_settings();
        };

        this.checks.get("enable_debug_overlay").onchange = (e) => {
            let enabled = (e.target as HTMLInputElement).checked;
            if (enabled) {
                debug_overlay.classList.remove("hide");
            } else {
                debug_overlay.classList.add("hide");
            }
            this.save_settings();
        };

        this.check_aggressive_seek = this.checks.get("aggressive_seeking");
        this.check_aggressive_seek.onchange = () => {
            this.save_settings();
        };

        this.checks.get("enable_video").onchange = (e) => {
            let enabled = (e.target as HTMLInputElement).checked;
            document.getElementById("video").classList.toggle("vanish", !enabled);
            document.getElementById("canvas").classList.toggle("vanish", enabled);
            this.save_settings();
            if (enabled) {
                wsSendSafe(this.webSocket, '"ResumeVideo"');
            } else {
                wsSendSafe(this.webSocket, '"PauseVideo"');
            }
        }

        // PointerHandler reads enabled pointer types dynamically; no handler rebuild needed.
        let upd_pointer = () => {
            this.save_settings();
        }
        this.checks.get("enable_mouse").onchange = upd_pointer;
        this.checks.get("enable_stylus").onchange = upd_pointer;
        this.checks.get("enable_touch").onchange = upd_pointer;

        this.checks.get("energysaving").onchange = (e) => {
            this.save_settings();
            this.toggle_energysaving((e.target as HTMLInputElement).checked);
        };

        this.checks.get("enable_custom_input_areas").onchange = () => {
            this.save_settings();
        };

        this.frame_rate_input.onchange = () => this.save_settings();
        this.range_min_pressure.onchange = () => this.save_settings();

        // server
        let upd_server_config = () => { this.save_settings(); this.send_server_config() };
        this.checks.get("uinput_support").onchange = upd_server_config;
        this.checks.get("capture_cursor").onchange = upd_server_config;
        this.scale_video_input.onchange = upd_server_config;
        this.codec_family_input.onchange = () => { this.save_settings(); this.updateCodecSupportInfo(); this.send_server_config(); };
        this.bitrate_select.onchange = upd_server_config;
        this.client_name_input.onchange = upd_server_config;
        this.frame_rate_input.onchange = upd_server_config;

        document.getElementById("refresh").onclick = () => wsSendSafe(this.webSocket, '"GetCapturableList"');
        document.getElementById("custom_input_areas").onclick = () => {
            wsSendSafe(this.webSocket, '"ChooseCustomInputAreas"');
        };
        this.capturable_select.onchange = () => this.send_server_config();
    }

    updateCodecSupportInfo() {
        let info = document.getElementById("codec_support_info");
        if (!info)
            return;
        info.textContent = "";
        info.className = "codec-info codec-grid";
        let MS = window.ManagedMediaSource || window.MediaSource;
        let items: [string, string][] = [
            ["H.264", 'video/mp4; codecs="avc1.42E01F"'],
            ["HEVC", 'video/mp4; codecs="hvc1.1.6.L93.B0"'],
            ["VP9", 'video/mp4; codecs="vp09"'],
            ["AV1", 'video/mp4; codecs="av01"'],
        ];
        for (let pair of items) {
            let badge = document.createElement("span");
            badge.className = "codec-pill";
            let supported = MS ? MS.isTypeSupported(pair[1]) : false;
            badge.classList.add(supported ? "ok" : "bad");
            badge.textContent = `${pair[0]} ${supported ? "✓" : "✕"}`;
            info.appendChild(badge);
        }
    }

    send_server_config() {
        let config = new Object(null);
        config["capturable_id"] = Number(this.capturable_select.value);
        for (const key of [
            "uinput_support",
            "capture_cursor"])
            config[key] = this.checks.get(key).checked;
        let [w, h] = calc_max_video_resolution(Number(this.scale_video_input.value));
        config["max_width"] = w;
        config["max_height"] = h;
        config["bitrate_kbps"] = Number(this.bitrate_select.value) || 0;
        config["codec_family"] = this.codec_family_input.value;
        config["frame_rate"] = frame_rate_scale(this.frame_rate_input.valueAsNumber);
        if (this.client_name_input.value)
            config["client_name"] = this.client_name_input.value;
        wsSendSafe(this.webSocket, JSON.stringify({ "Config": config }));
    }

    save_settings() {
        let settings = Object(null);
        for (const [key, elem] of this.checks.entries())
            settings[key] = elem.checked;
        settings["frame_rate"] = frame_rate_scale(this.frame_rate_input.valueAsNumber).toString();
        settings["scale_video"] = this.scale_video_input.value;
        settings["codec_family"] = this.codec_family_input.value;
        settings["bitrate_kbps"] = this.bitrate_select.value;
        settings["min_pressure"] = this.range_min_pressure.value;
        settings["pressure_curve"] = this.pressure_curve_input.value;
        settings["pressure_gamma"] = this.pressure_gamma_input.value;
        settings["custom_input_areas"] = this.custom_input_areas;
        settings["client_name"] = this.client_name_input.value;
        settings["settings_schema"] = 2;
        localStorage.setItem("settings", JSON.stringify(settings));
    }

    load_settings() {
        let settings_string = localStorage.getItem("settings");
        if (settings_string === null) {
            this.frame_rate_input.value = frame_rate_scale_inv(30).toString();
            this.frame_rate_output.value = (30).toString();
            this.scale_video_input.value = "1920";
            this.scale_video_output.value = resolutionPresetBoxText(1920);
            return;
        }
        try {
            let settings = JSON.parse(settings_string);
            // One-time migration away from experimental codec/resolution settings saved during debugging.
            let migrated = Number(settings["settings_schema"]) !== 2;
            if (migrated) {
                settings["scale_video"] = "1920";
                settings["codec_family"] = "h264";
                settings["bitrate_kbps"] = "0";
            }
            for (const [key, elem] of this.checks.entries()) {
                if (typeof settings[key] === "boolean")
                    elem.checked = settings[key];
            }
            let upd_limit = settings["frame_rate"];
            if (upd_limit)
                this.frame_rate_input.value = frame_rate_scale_inv(upd_limit).toString();
            else
                this.frame_rate_input.value = frame_rate_scale_inv(30).toString();
            this.frame_rate_output.value = Math.round(frame_rate_scale(this.frame_rate_input.valueAsNumber)).toString();

            let scale_video = Number(settings["scale_video"]);
            if (![0, 1280, 1920, 2560].includes(scale_video))
                scale_video = 1920;
            this.scale_video_input.value = String(scale_video);
            this.scale_video_output.value = resolutionPresetBoxText(scale_video);

            let codecFamily = settings["codec_family"];
            if (!["h264", "hevc", "vp9", "av1"].includes(codecFamily))
                codecFamily = "h264";
            this.codec_family_input.value = codecFamily;
            let bitrateVal = String(Number(settings["bitrate_kbps"]));
            if (!["0", "4000", "6000", "8000", "12000", "16000", "25000"].includes(bitrateVal))
                bitrateVal = "0";
            this.bitrate_select.value = bitrateVal;

            let min_pressure = settings["min_pressure"];
            if (min_pressure !== undefined)
                this.range_min_pressure.value = min_pressure;
            let curve = settings["pressure_curve"];
            if (typeof curve === "string" && ["linear", "soft", "firm", "custom"].includes(curve))
                this.pressure_curve_input.value = curve;
            let gamma = Number(settings["pressure_gamma"]);
            if (isFinite(gamma) && gamma >= 0.3 && gamma <= 3)
                this.pressure_gamma_input.value = String(gamma);
            this.pressure_gamma_output.value = Number(this.pressure_gamma_input.value).toFixed(2);

            this.custom_input_areas = settings["custom_input_areas"];
            if (migrated) this.save_settings();

            if (this.checks.get("lefty").checked) {
                this.settings.classList.add("lefty");
            }

            if (!this.checks.get("enable_video").checked || this.checks.get("energysaving").checked) {
                this.checks.get("enable_video").checked = false;
                if (this.checks.get("energysaving").checked)
                    this.checks.get("enable_video").disabled = true;
                document.getElementById("video").classList.add("vanish");
                document.getElementById("canvas").classList.remove("vanish");
            }

            if (this.checks.get("energysaving").checked) {
                this.toggle_energysaving(true);
            }

            if (this.checks.get("enable_debug_overlay").checked) {
                debug_overlay.classList.remove("hide");
            }


            if (document.getElementById("custom_input_areas").classList.contains("hide")) {
                this.checks.get("enable_custom_input_areas").checked = false;
            }

            let client_name = settings["client_name"];
            if (client_name)
                this.client_name_input.value = client_name;

        } catch {
            log(LogLevel.DEBUG, "Failed to load settings.")
            return;
        }
    }

    stretched_video() {
        return this.checks.get("stretch").checked
    }

    pointer_types() {
        let ptrs = [];
        if (this.checks.get("enable_mouse").checked)
            ptrs.push("mouse");
        if (this.checks.get("enable_stylus").checked)
            ptrs.push("pen");
        if (this.checks.get("enable_touch").checked)
            ptrs.push("touch");
        return ptrs;
    }

    toggle() {
        this.settings.classList.toggle("hide");
        this.visible = !this.visible;
    }

    onCapturableList(window_names: string[]) {
        let current_selection = undefined;
        if (this.capturable_select.selectedOptions[0])
            current_selection = this.capturable_select.selectedOptions[0].textContent;
        let new_index: number;
        this.capturable_select.innerText = "";
        window_names.forEach((name, i) => {
            let option = document.createElement("option");
            option.value = String(i);
            option.innerText = name;
            this.capturable_select.appendChild(option);
            if (name === current_selection)
                new_index = i;
        });
        if (new_index !== undefined)
            this.capturable_select.value = String(new_index);
        else if (current_selection)
            // Can't find the window, so don't select anything
            this.capturable_select.value = "";
    }

    toggle_energysaving(energysaving: boolean) {
        let canvas = fresh_canvas();
        if (energysaving) {
            let ctx = canvas.getContext("2d");
            ctx.fillStyle = "#000";
            ctx.fillRect(0, 0, canvas.width, canvas.height);
        }

        if (energysaving) {
            this.checks.get("enable_video").checked = false;
            this.checks.get("enable_video").disabled = true;
            this.checks.get("enable_video").dispatchEvent(new Event("change"));
        } else
            this.checks.get("enable_video").disabled = false;
        if (settings)
            ensureInputHandlers(this.webSocket);
    }

    video_enabled(): boolean {
        return this.checks.get("enable_video").checked;
    }
}

let settings: Settings;
let debug_overlay: HTMLElement;
let last_pointer_data: Object;

function pressureGammaForCurve(curve: string, customGamma: number): number {
    switch (curve) {
        case "soft":
            return 1.5;
        case "firm":
            return 0.65;
        case "custom":
            return (isFinite(customGamma) && customGamma >= 0.3 && customGamma <= 3) ? customGamma : 1.0;
        default:
            return 1.0;
    }
}

// Pure pressure curve mapper; hover/zero-contact pressure stays zero rather than inheriting min floor.
function mapPressureCurve(rawPressure: number, curve: string, customGamma: number, minPressure: number, inContact: boolean): number {
    let raw = isFinite(rawPressure) ? Math.min(1, Math.max(0, rawPressure)) : 0;
    if (!inContact || raw <= 0)
        return 0;
    let gamma = pressureGammaForCurve(curve, customGamma);
    let mapped = Math.pow(raw, gamma);
    let floor = isFinite(minPressure) ? Math.min(1, Math.max(0, minPressure)) : 0;
    return Math.min(1, Math.max(mapped, floor));
}

function shouldSuppressTouchForPen(pointerType: string, eventType: string, penContactCount: number, nowMs: number, penHoldUntilMs: number, enabled: boolean): boolean {
    if (!enabled || pointerType !== "touch")
        return false;
    return penContactCount > 0 || nowMs < penHoldUntilMs;
}

// Extract ordered, non-empty, deduplicated coalesced samples including the latest parent sample.
function collectCoalescedSamples(event: PointerEvent, eventType: string): PointerEvent[] {
    if (eventType !== "pointermove")
        return [event];
    let list: PointerEvent[] = [];
    if (typeof event.getCoalescedEvents === "function") {
        try {
            let got = event.getCoalescedEvents();
            if (got && got.length > 0)
                list = Array.prototype.slice.call(got);
        } catch (_) {
            list = [];
        }
    }
    if (list.length === 0)
        list = [event];
    else {
        let last: any = list[list.length - 1];
        if (last.timeStamp < event.timeStamp || last.clientX !== event.clientX || last.clientY !== event.clientY || last.pressure !== event.pressure)
            list.push(event);
    }
    let out: PointerEvent[] = [];
    let prevKey = "";
    for (let item of list) {
        if (!item)
            continue;
        let key = `${item.pointerId}:${item.timeStamp}:${item.clientX}:${item.clientY}:${item.pressure}`;
        if (key !== prevKey) {
            out.push(item);
            prevKey = key;
        }
    }
    return out.length > 0 ? out : [event];
}

class PEvent {
    event_type: string;
    pointer_id: number;
    timestamp: number;
    is_primary: boolean;
    pointer_type: string;
    button: number;
    buttons: number;
    x: number;
    y: number;
    // movement_x: number;
    // movement_y: number;
    pressure: number;
    tilt_x: number;
    tilt_y: number;
    twist: number;
    width: number;
    height: number;

    constructor(eventType: string, event: PointerEvent, targetRect: DOMRect) {
        let diag_len = Math.sqrt(targetRect.width * targetRect.width + targetRect.height * targetRect.height)
        this.event_type = eventType.toString();
        this.pointer_id = event.pointerId;
        this.timestamp = Math.round(event.timeStamp * 1000);
        this.is_primary = event.isPrimary;
        this.pointer_type = event.pointerType;
        let btn = event.button;
        // for some reason the secondary and auxiliary buttons are ordered differently for
        // the button and buttons properties
        if (btn == 2)
            btn = 1;
        else if (btn == 1)
            btn = 2;
        this.button = (btn < 0 ? 0 : 1 << btn);
        this.buttons = event.buttons;
        let x_offset = 0;
        let y_offset = 0;
        let x_scale = 1;
        let y_scale = 1;
        if (settings.checks.get("enable_custom_input_areas").checked) {
            let custom_input_area: Rect = null;
            if (settings.custom_input_areas) {
                if (event.pointerType == "mouse") {
                    custom_input_area = settings.custom_input_areas.mouse;
                } else if (event.pointerType == "touch") {
                    custom_input_area = settings.custom_input_areas.touch;
                } else if (event.pointerType == "pen") {
                    custom_input_area = settings.custom_input_areas.pen;
                }
            }
            if (custom_input_area) {
                x_scale = custom_input_area.w;
                y_scale = custom_input_area.h;
                x_offset = custom_input_area.x;
                y_offset = custom_input_area.y;
            }
        }
        this.x = (event.clientX - targetRect.left) / targetRect.width * x_scale + x_offset;
        this.y = (event.clientY - targetRect.top) / targetRect.height * y_scale + y_offset;
        // this.movement_x = event.movementX ? event.movementX : 0;
        // this.movement_y = event.movementY ? event.movementY : 0;
        let inContact = eventType == "pointerdown" || (event.buttons & 1) != 0 || (event.pressure > 0 && eventType != "pointerover" && eventType != "pointerenter");
        let curve = settings.pressure_curve_input ? settings.pressure_curve_input.value : "linear";
        let customGamma = settings.pressure_gamma_input ? settings.pressure_gamma_input.valueAsNumber : 1;
        let minPressure = settings.range_min_pressure ? settings.range_min_pressure.valueAsNumber : 0;
        this.pressure = mapPressureCurve(event.pressure, curve, customGamma, minPressure, inContact);
        this.tilt_x = Math.max(-90, Math.min(90, event.tiltX || 0));
        this.tilt_y = Math.max(-90, Math.min(90, event.tiltY || 0));
        this.width = event.width / diag_len;
        this.height = event.height / diag_len;
        this.twist = event.twist;
    }
}

class WEvent {
    dx: number;
    dy: number;
    timestamp: number;

    constructor(event: WheelEvent) {
        /* The WheelEvent can have different scrolling modes that affect how much scrolling
         * should be done. Unfortunately there is not always a way to accurately convert the scroll
         * distance into pixels. Thus the following is a guesstimate and scales the WheelEvent's
         * deltaX/Y values accordingly.
         */
        let scale = 1;
        switch (event.deltaMode) {
            case 0x01: // DOM_DELTA_LINE
                scale = 10;
                break;
            case 0x02: // DOM_DELTA_PAGE
                scale = 1000;
                break;
            default: // DOM_DELTA_PIXEL
        }
        this.dx = Math.round(scale * event.deltaX);
        this.dy = Math.round(scale * event.deltaY);
        this.timestamp = Math.round(event.timeStamp * 1000);
    }
}

// in milliseconds
const fade_time = 5000;

const vs_source = `
  attribute vec3 aVertex;
  uniform float uTime;
  varying lowp vec4 vColor;

  void main() {
    float dt = uTime - aVertex[2];
    gl_Position = vec4(aVertex[0], aVertex[1], 1.0, 1.0);
    vColor = vec4(0.0, 170.0/255.0, 1.0, 1.0) * max(1.0 - dt/${fade_time}.0, 0.0);
  }
`;

const fs_source = `
  varying lowp vec4 vColor;

  void main() {
    gl_FragColor = vColor;
  }
`;

class Painter {
    canvas: HTMLCanvasElement;
    gl: WebGLRenderingContext;

    /* Store lines currently being drawn.
     *
     * Keys are pointerIds, values are an array of the last position (x, y), thickness and event
     * time and another array with vertices to be used by webgl. Each vertex is made of 3 floats, x
     * and y coordinates and the event time. Vertices always come in pairs of two. Two such vertices
     * describe the edges of the line to be drawn with regard to it's thickness. TRIANGLE_STRIP is
     * then used to connect them and draw an actual line with some thickness depending on the
     * pressure applied.
     */
    lines_active: Map<number, [[number, number, number, number], number[]]>

    // Array of vertices that are not actively drawn anymore and do not need updates, except
    // removing them after they faded away.
    lines_old: number[][];
    vertex_attr: GLint;
    vertex_buffer: WebGLBuffer;
    time_attr: WebGLUniformLocation;
    initialized: boolean;

    constructor(canvas: HTMLCanvasElement) {
        this.canvas = canvas;
        canvas.width = window.innerWidth * window.devicePixelRatio;
        canvas.height = window.innerHeight * window.devicePixelRatio;
        this.gl = canvas.getContext("webgl");
        if (this.gl) {
            this.lines_active = new Map();
            this.lines_old = [];
            this.setupWebGL();
        }
    }

    loadShader(type, source): WebGLShader {
        let gl = this.gl;
        const shader = gl.createShader(type);
        gl.shaderSource(shader, source);
        gl.compileShader(shader);
        if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
            log(LogLevel.WARN, "Failed to compile shaders: " + gl.getShaderInfoLog(shader));
            gl.deleteShader(shader);
            return null;
        }
        return shader;
    }

    setupWebGL() {
        let gl = this.gl;
        gl.enable(gl.BLEND);
        gl.clearColor(0, 0, 0, 0);
        gl.clear(gl.COLOR_BUFFER_BIT);

        const vertex_shader = this.loadShader(gl.VERTEX_SHADER, vs_source);
        const fragment_shader = this.loadShader(gl.FRAGMENT_SHADER, fs_source);
        if (!vertex_shader || !fragment_shader)
            return;
        const shader_program = gl.createProgram();
        gl.attachShader(shader_program, vertex_shader);
        gl.attachShader(shader_program, fragment_shader);
        gl.linkProgram(shader_program);

        if (!gl.getProgramParameter(shader_program, gl.LINK_STATUS)) {
            log(LogLevel.WARN, "Unable to initialize the shader program: " + gl.getProgramInfoLog(shader_program));
            return;
        }
        this.vertex_attr = gl.getAttribLocation(shader_program, "aVertex");
        this.time_attr = gl.getUniformLocation(shader_program, "uTime");
        this.vertex_buffer = gl.createBuffer();
        gl.bindBuffer(gl.ARRAY_BUFFER, this.vertex_buffer);
        gl.vertexAttribPointer(this.vertex_attr, 3, gl.FLOAT, false, 0, 0);
        gl.enableVertexAttribArray(this.vertex_attr);
        gl.useProgram(shader_program);
        this.initialized = true;
        requestAnimationFrame(() => this.render());
    }

    render() {
        // only do work if necessary
        if (!check_video.checked && (this.lines_active.size > 0 || this.lines_old.length > 0)) {
            if (this.lines_old.length > 0) {
                if (performance.now() - this.lines_old[0][this.lines_old[0].length - 1] > fade_time)
                    this.lines_old.shift();
            }
            let gl = this.gl;
            gl.viewport(0, 0, this.canvas.width, this.canvas.height);
            gl.clear(gl.COLOR_BUFFER_BIT);
            gl.uniform1f(this.time_attr, performance.now());
            gl.bindBuffer(gl.ARRAY_BUFFER, this.vertex_buffer);
            for (let vertices of this.lines_old) {
                gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(vertices), gl.DYNAMIC_DRAW);
                gl.drawArrays(gl.TRIANGLE_STRIP, 0, vertices.length / 3)
            }
            for (let [_, vertices] of this.lines_active.values()) {
                // sometimes there are no linesegments because there has been only a single
                // PointerEvent
                if (vertices.length == 0)
                    continue;
                gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(vertices), gl.DYNAMIC_DRAW);
                gl.drawArrays(gl.TRIANGLE_STRIP, 0, vertices.length / 3)
            }
        }
        requestAnimationFrame(() => this.render());
    }

    appendEventToLine(event: PointerEvent) {
        let line = this.lines_active.get(event.pointerId);
        if (!line) {
            line = [null, []];
            this.lines_active.set(event.pointerId, line)
        }
        let max_pixels = Math.max(this.canvas.width, this.canvas.height);
        let x = event.clientX * window.devicePixelRatio / this.canvas.width * 2 - 1;
        let y = 1 - event.clientY * window.devicePixelRatio / this.canvas.height * 2;
        let delta = event.pressure + 0.4;
        let t = performance.now();
        // to draw a line segment, there has to be some previous position
        if (line[0]) {
            let [x0, y0, delta0, t0] = line[0];
            // get vector perpendicular to the linesegment to calculate quadrangel around the
            // segment with appropriate thickness
            let dx = (y - y0);
            let dy = -(x - x0);
            let dd = Math.sqrt(dx ** 2 + dy ** 2);
            if (dd == 0) {
                return;
            }
            dx = dx / dd * max_pixels / this.canvas.width * 0.004;
            dy = dy / dd * max_pixels / this.canvas.height * 0.004;

            if (line[1].length == 0)
                line[1].push(
                    x0 + delta0 * dx, y0 + delta0 * dy, t0, x0 - delta0 * dx, y0 - delta0 * dy, t0,
                );
            line[1].push(
                x + delta * dx, y + delta * dy, t, x - delta * dx, y - delta * dy, t
            )
        }
        line[0] = [x, y, delta, t];
    }

    onstart(event: PointerEvent) {
        this.appendEventToLine(event);
    }

    onmove(event: PointerEvent) {
        if (this.lines_active.has(event.pointerId)) {
            const events = typeof event.getCoalescedEvents === 'function' ? event.getCoalescedEvents() : [event];
            for (const e of events) {
                this.appendEventToLine(e);
            }
        }
    }

    onstop(event: PointerEvent) {
        let lines = this.lines_active.get(event.pointerId);
        if (lines) {
            if (lines[1].length > 0)
                this.lines_old.push(lines[1]);
            this.lines_active.delete(event.pointerId);
        }
    }
}

let pointer_rect_cache: DOMRect = null;
let pointer_rect_cache_target: Element = null;

// Smooth, pressure-aware pen-tip halo with graceful fade-out (笔尖渐隐).
const pen_cursor_fx = {
    el: null as HTMLElement,
    raf: 0,
    x: 0,
    y: 0,
    targetX: 0,
    targetY: 0,
    size: 16,
    targetSize: 16,
    opacity: 0,
    targetOpacity: 0,
    lastEventMs: 0,
    lastFrameMs: 0,
    contact: false,
    active: false,
};

function penCursorFrame(now: number) {
    let st = pen_cursor_fx;
    let dt = st.lastFrameMs > 0 ? Math.max(1, now - st.lastFrameMs) : 16;
    st.lastFrameMs = now;
    if (st.el && st.active) {
        let idleMs = now - st.lastEventMs;
        let idleLimit = st.contact ? 520 : 850;
        if (idleMs > idleLimit)
            st.targetOpacity = 0;

        st.x += (st.targetX - st.x) * 0.45;
        st.y += (st.targetY - st.y) * 0.45;
        st.size += (st.targetSize - st.size) * 0.28;
        if (st.targetOpacity >= st.opacity) {
            st.opacity = Math.min(st.targetOpacity, st.opacity + dt / 120.0 * 0.25 + 0.03);
        } else {
            // Smooth ~450 ms linear fade-out once pen lifts or leaves.
            st.opacity = Math.max(st.targetOpacity, st.opacity - (dt / 450.0) * 0.95);
        }

        if (st.opacity <= 0.01 && st.targetOpacity === 0) {
            st.opacity = 0;
            st.active = false;
            st.el.style.opacity = "0";
            st.el.style.display = "none";
        } else {
            let scale = st.size / 28.0;
            st.el.style.transform = `translate3d(${st.x - 14}px, ${st.y - 14}px, 0) scale(${scale.toFixed(3)})`;
            st.el.style.opacity = st.opacity.toFixed(3);
        }
    }
    window.requestAnimationFrame(penCursorFrame);
}

function updatePenCursorVisual(event: PointerEvent, event_type: string) {
    let st = pen_cursor_fx;
    if (!st.el)
        st.el = document.getElementById("pen_cursor");
    if (!st.el)
        return;
    let cb = settings && settings.checks.get("pen_cursor_show");
    if (cb && !cb.checked) {
        st.active = false;
        st.opacity = 0;
        st.el.style.display = "none";
        return;
    }
    if (event.pointerType !== "pen" && event.pointerType !== "mouse")
        return;

    let now = performance.now();
    st.lastEventMs = now;
    st.targetX = event.clientX;
    st.targetY = event.clientY;
    if (!st.active) {
        st.x = st.targetX;
        st.y = st.targetY;
        st.opacity = 0;
        st.size = st.targetSize;
        st.el.style.display = "block";
    }

    if (event_type === "pointerleave" || event_type === "pointerout" || event_type === "pointercancel") {
        st.contact = false;
        st.targetOpacity = 0;
    } else if (event_type === "pointerdown" || (event.buttons & 1) !== 0) {
        st.contact = true;
        let pr = isFinite(event.pressure) ? Math.max(0, Math.min(1, event.pressure)) : 0;
        st.targetSize = 17 + pr * 17;
        st.targetOpacity = 0.95;
    } else if (event_type === "pointerup") {
        st.contact = false;
        st.targetSize = 14;
        st.targetOpacity = 0.45;
        st.lastEventMs = now - 200; // fade shortly after lift
    } else {
        st.contact = false;
        st.targetSize = 14;
        st.targetOpacity = event.pointerType === "pen" ? 0.55 : 0.75;
    }
    st.active = true;
    if (!st.raf)
        st.raf = window.requestAnimationFrame(penCursorFrame);
}

class PointerHandler {
    webSocket: WebSocket;
    penContactIds: Set<number>;
    penHoldUntilMs: number;
    activeTouches: Map<number, { event: PointerEvent, rect: DOMRect }>;
    suppressedTouchIds: Set<number>;
    queuedMove: { event: PointerEvent, rect: DOMRect } | null;
    moveFramePending: boolean;
    gestureTouches: Map<number, { x: number, y: number }>;
    gestureSuppressedIds: Set<number>;
    gestureActive: boolean;
    gesturePrev: { cx: number, cy: number, dist: number } | null;
    gestureStartMs: number;
    gestureMovePx: number;
    pinchAccum: number;
    panXAccum: number;
    panYAccum: number;
    gestureFramePending: boolean;
    gestureCtrlHeld: boolean;

    constructor(webSocket: WebSocket) {
        let video = document.getElementById("video");
        let canvas = document.getElementById("canvas");
        this.webSocket = webSocket;
        this.penContactIds = new Set();
        this.penHoldUntilMs = 0;
        this.activeTouches = new Map();
        this.suppressedTouchIds = new Set();
        this.queuedMove = null;
        this.moveFramePending = false;
        this.gestureTouches = new Map();
        this.gestureSuppressedIds = new Set();
        this.gestureActive = false;
        this.gesturePrev = null;
        this.gestureStartMs = 0;
        this.gestureMovePx = 0;
        this.pinchAccum = 1;
        this.panXAccum = 0;
        this.panYAccum = 0;
        this.gestureFramePending = false;
        this.gestureCtrlHeld = false;
        gestureReleaseHook = () => this.endGestureCleanup();
        pointer_rect_cache = null;
        pointer_rect_cache_target = null;

        video.onpointerdown = (e) => this.onEvent(e, "pointerdown");
        video.onpointerup = (e) => this.onEvent(e, "pointerup");
        video.onpointercancel = (e) => this.onEvent(e, "pointercancel");
        video.onpointermove = (e) => this.onEvent(e, "pointermove");
        video.onpointerout = (e) => this.onEvent(e, "pointerout");
        video.onpointerleave = (e) => this.onEvent(e, "pointerleave");
        video.onpointerenter = (e) => this.onEvent(e, "pointerenter");
        video.onpointerover = (e) => this.onEvent(e, "pointerover");

        let painter: Painter;
        if (!settings.checks.get("energysaving").checked)
            painter = new Painter(canvas as HTMLCanvasElement);

        if (painter && painter.initialized) {
            canvas.onpointerdown = (e) => { this.onEvent(e, "pointerdown"); painter.onstart(e); };
            canvas.onpointerup = (e) => { this.onEvent(e, "pointerup"); painter.onstop(e); };
            canvas.onpointercancel = (e) => { this.onEvent(e, "pointercancel"); painter.onstop(e); };
            canvas.onpointermove = (e) => { this.onEvent(e, "pointermove"); painter.onmove(e); };
            canvas.onpointerout = (e) => { this.onEvent(e, "pointerout"); painter.onstop(e); };
            canvas.onpointerleave = (e) => { this.onEvent(e, "pointerleave"); painter.onstop(e); };
            canvas.onpointerenter = (e) => { this.onEvent(e, "pointerenter"); painter.onmove(e); };
            canvas.onpointerover = (e) => { this.onEvent(e, "pointerover"); painter.onmove(e); };
        } else {
            canvas.onpointerdown = (e) => this.onEvent(e, "pointerdown");
            canvas.onpointerup = (e) => this.onEvent(e, "pointerup");
            canvas.onpointercancel = (e) => this.onEvent(e, "pointercancel");
            canvas.onpointermove = (e) => this.onEvent(e, "pointermove");
            canvas.onpointerout = (e) => this.onEvent(e, "pointerout");
            canvas.onpointerleave = (e) => this.onEvent(e, "pointerleave");
            canvas.onpointerenter = (e) => this.onEvent(e, "pointerenter");
            canvas.onpointerover = (e) => this.onEvent(e, "pointerover");
        }

        // This is a workaround for the following Safari/WebKit bug:
        // https://bugs.webkit.org/show_bug.cgi?id=217430
        // I have no idea why this works but it does.
        video.ontouchmove = (e) => e.preventDefault();
        canvas.ontouchmove = (e) => e.preventDefault();

        for (let elem of [video, canvas]) {
            elem.onwheel = (e) => {
                wsSendSafe(currentSocket || this.webSocket, JSON.stringify({ "WheelEvent": new WEvent(e) }));
            }
        }
    }

    gestureEnabledFlag(): boolean {
        return !!(settings && settings.checks.get("gesture_enabled") && settings.checks.get("gesture_enabled").checked);
    }

    gesturePair() {
        let vals = Array.from(this.gestureTouches.values());
        let a = vals[0], b = vals[1];
        return {
            cx: (a.x + b.x) / 2,
            cy: (a.y + b.y) / 2,
            dist: Math.hypot(a.x - b.x, a.y - b.y),
        };
    }

    setGestureCtrlHold(hold: boolean) {
        if (hold === this.gestureCtrlHeld)
            return;
        this.gestureCtrlHeld = hold;
        sendModKeyEvent(hold ? "down" : "up", "ControlLeft", "Control");
    }

    endGestureCleanup() {
        this.setGestureCtrlHold(false);
        this.gestureActive = false;
        this.gesturePrev = null;
        this.gestureTouches.clear();
        this.gestureSuppressedIds.clear();
        this.pinchAccum = 1;
        this.panXAccum = 0;
        this.panYAccum = 0;
    }

    flushGestureNow() {
        let sock = currentSocket || this.webSocket;
        if (this.pinchAccum > 1.015 || this.pinchAccum < 0.985) {
            this.setGestureCtrlHold(true);
            let dy = Math.round((this.pinchAccum - 1) * 260);
            if (dy !== 0)
                wsSendSafe(sock, JSON.stringify({ "WheelEvent": { dx: 0, dy: dy, timestamp: Math.floor(Date.now()) } }));
        } else if (Math.abs(this.panXAccum) > 2 || Math.abs(this.panYAccum) > 2) {
            this.setGestureCtrlHold(false);
            let dx = Math.round(-this.panXAccum);
            let dy = Math.round(-this.panYAccum);
            wsSendSafe(sock, JSON.stringify({ "WheelEvent": { dx: dx, dy: dy, timestamp: Math.floor(Date.now()) } }));
        }
        this.pinchAccum = 1;
        this.panXAccum = 0;
        this.panYAccum = 0;
    }

    // Returns true when the touch is handled by gesture mapping and must not be injected as touch to Windows.
    handleGestureTouch(event: PointerEvent, event_type: string, now: number): boolean {
        let isTerm = (event_type == "pointerup" || event_type == "pointercancel" || event_type == "pointerleave" || event_type == "pointerout");
        if (!isTerm && (event_type == "pointerdown" || this.gestureTouches.has(event.pointerId))) {
            this.gestureTouches.set(event.pointerId, { x: event.clientX, y: event.clientY });
        }
        let penIdle = this.penContactIds.size === 0 && now >= this.penHoldUntilMs;
        let inGesture = this.gestureEnabledFlag() && (this.gestureActive || this.gestureSuppressedIds.has(event.pointerId) || (this.gestureTouches.size >= 2 && penIdle));
        if (inGesture) {
            this.gestureSuppressedIds.add(event.pointerId);
            if (isTerm) {
                let wasTwo = this.gestureTouches.size >= 2;
                this.gestureTouches.delete(event.pointerId);
                this.gestureSuppressedIds.delete(event.pointerId);
                if (this.gestureActive && this.gestureTouches.size < 2) {
                    this.flushGestureNow();
                    this.setGestureCtrlHold(false);
                    if (wasTwo && settings.checks.get("gesture_tap_undo") && settings.checks.get("gesture_tap_undo").checked
                        && (now - this.gestureStartMs) < 300 && this.gestureMovePx < 22) {
                        sendShortcutAction("KeyZ", "z", { ctrl: true });
                    }
                    this.gestureActive = false;
                    this.gesturePrev = null;
                    this.pinchAccum = 1;
                    this.panXAccum = 0;
                    this.panYAccum = 0;
                }
                return true;
            }
            if (this.gestureTouches.size >= 2 && penIdle) {
                let cur = this.gesturePair();
                if (!this.gestureActive) {
                    this.gestureActive = true;
                    this.gestureStartMs = now;
                    this.gestureMovePx = 0;
                    this.gesturePrev = cur;
                    this.pinchAccum = 1;
                    this.panXAccum = 0;
                    this.panYAccum = 0;
                } else {
                    let d = computePinchPan(this.gesturePrev, cur);
                    this.pinchAccum *= d.scale;
                    this.panXAccum += d.dx;
                    this.panYAccum += d.dy;
                    this.gestureMovePx += Math.hypot(d.dx, d.dy);
                    this.gesturePrev = cur;
                    if (!this.gestureFramePending) {
                        this.gestureFramePending = true;
                        window.requestAnimationFrame(() => { this.gestureFramePending = false; this.flushGestureNow(); });
                    }
                }
            }
            return true;
        }
        if (isTerm) {
            this.gestureTouches.delete(event.pointerId);
            this.gestureSuppressedIds.delete(event.pointerId);
        }
        return false;
    }

    flushPendingMove() {
        if (this.queuedMove) {
            let m = this.queuedMove;
            this.queuedMove = null;
            wsSendSafe(currentSocket || this.webSocket, JSON.stringify({
                "PointerEvent": new PEvent("pointermove", m.event, m.rect)
            }));
        }
    }

    // Re-bind DOM target handlers (fresh_canvas() may replace <canvas> in energysaving mode).
    bindTargets() {
        let v = document.getElementById("video");
        let c = document.getElementById("canvas");
        for (let el of [v, c]) {
            if (!el) continue;
            (el as HTMLElement).onpointerdown = (e) => this.onEvent(e as PointerEvent, "pointerdown");
            (el as HTMLElement).onpointerup = (e) => this.onEvent(e as PointerEvent, "pointerup");
            (el as HTMLElement).onpointercancel = (e) => this.onEvent(e as PointerEvent, "pointercancel");
            (el as HTMLElement).onpointermove = (e) => this.onEvent(e as PointerEvent, "pointermove");
            (el as HTMLElement).onpointerout = (e) => this.onEvent(e as PointerEvent, "pointerout");
            (el as HTMLElement).onpointerleave = (e) => this.onEvent(e as PointerEvent, "pointerleave");
            (el as HTMLElement).onpointerenter = (e) => this.onEvent(e as PointerEvent, "pointerenter");
            (el as HTMLElement).onpointerover = (e) => this.onEvent(e as PointerEvent, "pointerover");
            (el as HTMLElement).onwheel = (e) => {
                wsSendSafe(currentSocket || this.webSocket, JSON.stringify({ "WheelEvent": new WEvent(e as WheelEvent) }));
            };
        }
    }

    updatePenCursor(event: PointerEvent, event_type: string) {
        updatePenCursorVisual(event, event_type);
    }

    onEvent(event: PointerEvent, event_type: string) {
        this.updatePenCursor(event, event_type);
        if (event_type == "pointerdown") {
            pointer_rect_cache = null;
            try {
                let t = event.target as Element;
                if (t && t.setPointerCapture)
                    t.setPointerCapture(event.pointerId);
            } catch (_) { }
        } else if (event_type == "pointerup" || event_type == "pointercancel") {
            try {
                let t = event.target as Element;
                if (t && t.hasPointerCapture && t.hasPointerCapture(event.pointerId))
                    t.releasePointerCapture(event.pointerId);
            } catch (_) { }
        }
        if (settings.checks.get("enable_debug_overlay").checked) {
            let props = [
                "altKey",
                "altitudeAngle",
                "azimuthAngle",
                "button",
                "buttons",
                "clientX",
                "clientY",
                "ctrlKey",
                "height",
                "isPrimary",
                "metaKey",
                "movementX",
                "movementY",
                "offsetX",
                "offsetY",
                "pageX",
                "pageY",
                "pointerId",
                "pointerType",
                "pressure",
                "screenX",
                "screenY",
                "shiftKey",
                "tangentialPressure",
                "tiltX",
                "tiltY",
                "timeStamp",
                "twist",
                "type",
                "width",
                "x",
                "y",
            ];
            if (!last_pointer_data) {
                last_pointer_data = {};
                for (let prop of props) {
                    let span_id = `prop_${prop}_span`;
                    let span = document.getElementById(span_id);
                    span = document.createElement("span");
                    span.id = span_id;
                    debug_overlay.appendChild(span);
                    debug_overlay.appendChild(document.createElement("br"));
                }
            }
            for (let prop of props) {
                let span_id = `prop_${prop}_span`;
                let span = document.getElementById(span_id);
                let v = event[prop];
                span.textContent = `${prop}: ${v}`;
                if (last_pointer_data[prop] == v) {
                    span.classList.remove("updated");
                } else {
                    span.classList.add("updated");
                    last_pointer_data[prop] = v;
                }
            }
        }
        let now = performance.now();
        if (event.pointerType === "touch" && this.handleGestureTouch(event, event_type, now))
            return;
        let palmEnabled = settings.checks.get("pen_palm_rejection") ? settings.checks.get("pen_palm_rejection").checked : true;
        if (event.pointerType == "pen") {
            let penContact = event_type == "pointerdown" || (event.buttons & 1) != 0 || event.pressure > 0;
            if (event_type == "pointerup" || event_type == "pointercancel" || event_type == "pointerleave" || event_type == "pointerout") {
                this.penContactIds.delete(event.pointerId);
                this.penHoldUntilMs = now + 450; // hold palm rejection briefly after pen lift
            } else if (penContact) {
                this.penContactIds.add(event.pointerId);
                this.penHoldUntilMs = now + 300;
            }
            // When pen makes contact, cancel any touches already injected to Windows so they never stick.
            if (palmEnabled && this.penContactIds.size > 0 && this.activeTouches.size > 0) {
                for (let [touchId, last] of this.activeTouches.entries()) {
                    let cancelEv = new PEvent("pointercancel", last.event, last.rect);
                    cancelEv.pressure = 0;
                    wsSendSafe(currentSocket || this.webSocket, JSON.stringify({ "PointerEvent": cancelEv }));
                    this.suppressedTouchIds.add(touchId);
                }
                this.activeTouches.clear();
            }
        } else if (event.pointerType == "touch") {
            // Once suppressed, ignore all subsequent events for this pointer until its terminal event,
            // regardless of palm toggle changes or grace expiry.
            if (this.suppressedTouchIds.has(event.pointerId)) {
                if (event_type == "pointerup" || event_type == "pointercancel")
                    this.suppressedTouchIds.delete(event.pointerId);
                return;
            }
            if (palmEnabled && shouldSuppressTouchForPen("touch", event_type, this.penContactIds.size, now, this.penHoldUntilMs, true)) {
                if (!this.activeTouches.has(event.pointerId)) {
                    // Touch was never sent (or already cancelled above): never emit orphan move/up.
                    this.suppressedTouchIds.add(event.pointerId);
                    if (event_type == "pointerup" || event_type == "pointercancel")
                        this.suppressedTouchIds.delete(event.pointerId);
                    return;
                }
            }
        }

        if (!settings.pointer_types().includes(event.pointerType))
            return;

        let target = event.target as Element;
        if (event_type == "pointerdown" || !pointer_rect_cache || pointer_rect_cache_target != target) {
            pointer_rect_cache = target.getBoundingClientRect();
            pointer_rect_cache_target = target;
        }
        let rect = pointer_rect_cache;

        if (event.pointerType == "touch") {
            if (event_type == "pointerdown" || event_type == "pointermove")
                this.activeTouches.set(event.pointerId, { event, rect });
            else if (event_type == "pointerup" || event_type == "pointercancel" || event_type == "pointerleave" || event_type == "pointerout")
                this.activeTouches.delete(event.pointerId);
        }

        if (event_type == "pointermove") {
            // Coalesce to at most one latest MOVE per display animation frame (60-120 Hz) instead of
            // sending hundreds of coalesced samples per second into the OS input queue.
            let samples = collectCoalescedSamples(event, event_type);
            this.queuedMove = { event: samples[samples.length - 1], rect };
            if (!this.moveFramePending) {
                this.moveFramePending = true;
                window.requestAnimationFrame(() => {
                    this.moveFramePending = false;
                    this.flushPendingMove();
                });
            }
        } else {
            // Terminal/state-changing events must flush preceding movement first to preserve ordering.
            this.flushPendingMove();
            wsSendSafe(currentSocket || this.webSocket, JSON.stringify({
                "PointerEvent": new PEvent(event_type, event, rect)
            }));
        }
        if (settings.visible) {
            settings.toggle();
        }
    }
}

function sendModKeyEvent(et: string, code: string, key: string) {
    wsSendSafe(currentSocket, JSON.stringify({
        "KeyboardEvent": { event_type: et, code: code, key: key, location: 1, alt: false, ctrl: false, shift: false, meta: false }
    }));
}

function sendShortcutAction(code: string, key: string, spec: { ctrl?: boolean, shift?: boolean, alt?: boolean }) {
    let f = shortcutModifierFlags(spec, latchedMods);
    for (let et of ["down", "up"]) {
        wsSendSafe(currentSocket, JSON.stringify({
            "KeyboardEvent": { event_type: et, code: code, key: key, location: 1, alt: f.alt, ctrl: f.ctrl, shift: f.shift, meta: false }
        }));
    }
}

function ensureInputHandlers(ws: WebSocket) {
    if (!pointerHandlerInst)
        pointerHandlerInst = new PointerHandler(ws);
    else {
        pointerHandlerInst.webSocket = ws;
        pointerHandlerInst.bindTargets();
    }
    if (!keyboardHandlerInst)
        keyboardHandlerInst = new KeyboardHandler(ws);
    else
        keyboardHandlerInst.webSocket = ws;
}

class KEvent {
    event_type: string;
    code: string;
    key: string;
    location: number;
    alt: boolean;
    ctrl: boolean;
    shift: boolean;
    meta: boolean;

    constructor(event_type: string, event: KeyboardEvent) {
        this.event_type = event_type;
        this.code = event.code;
        this.key = event.key;
        this.location = event.location;
        this.alt = event.altKey;
        this.ctrl = event.ctrlKey;
        this.shift = event.shiftKey;
        this.meta = event.metaKey;
    }
}

class KeyboardHandler {
    webSocket: WebSocket;

    constructor(webSocket: WebSocket) {
        this.webSocket = webSocket;

        let d = document;
        let s = document.getElementById("settings")

        // Consume all KeyboardEvents, except the settings menu is open.
        // this avoids making the main/video/canvas element focusable by using
        // a tabindex which interferes with PointerEvent than can be considered
        // hovering.

        function settings_hidden() {
            return s.classList.contains("hide") || s.classList.contains("vanish");
        }

        d.onkeydown = (e) => {
            if (!settings_hidden())
                return true;
            if (e.repeat)
                return this.onEvent(e, "repeat");
            return this.onEvent(e, "down");
        };
        d.onkeyup = (e) => {
            if (!settings_hidden())
                return true;
            return this.onEvent(e, "up");
        };
        d.onkeypress = (e) => {
            if (!settings_hidden())
                return true;
            e.preventDefault();
            e.stopPropagation();
            return false;
        };
    }

    onEvent(event: KeyboardEvent, event_type: string) {
        wsSendSafe(currentSocket || this.webSocket, JSON.stringify({ "KeyboardEvent": new KEvent(event_type, event) }));
        event.preventDefault();
        event.stopPropagation();
        return false;
    }
}

function frame_rate_stats() {
    let t = performance.now();
    let fps = Math.round(frame_count / (t - last_fps_calc) * 10000) / 10;
    fps_out.value = fps.toString();
    frame_count = 0;
    last_fps_calc = t;
    setTimeout(() => frame_rate_stats(), 1500);
}

interface CatchUpDecision {
    mode: string;
    playbackRate: number;
    targetTime: number;
    backlogMs: number;
    shouldRestart: boolean;
}

// Pure decision function for low-latency MSE playback (also unit-tested from Node).
function evaluateVideoCatchUp(
    currentTime: number,
    bufferedEnd: number,
    readyState: number,
    aggressive: boolean,
    queuedSegments: number,
    nowMs: number,
    lastSeekMs: number,
): CatchUpDecision {
    const backlogSec = (isFinite(currentTime) && isFinite(bufferedEnd))
        ? Math.max(0, bufferedEnd - currentTime)
        : 0;
    const softLimit = aggressive ? 0.08 : 0.30; // 80 ms gentle catch-up target by default
    const hardLimit = aggressive ? 0.35 : 1.20; // hard live-edge seek threshold
    let mode = "normal";
    let rate = 1.0;
    let target = currentTime;
    if (backlogSec > hardLimit && (nowMs - lastSeekMs >= 500 || nowMs < lastSeekMs)) {
        mode = "seek";
        target = Math.max(currentTime, bufferedEnd - 0.04);
    } else if (backlogSec > softLimit && readyState >= 2) {
        mode = "speed";
        rate = Math.min(2.0, Math.max(1.15, 1.0 + (backlogSec - softLimit) * 3.0));
    }
    return {
        mode,
        playbackRate: rate,
        targetTime: target,
        backlogMs: Math.round(backlogSec * 1000),
        // Never auto-restart the stream from background catch-up timers.
        shouldRestart: false,
    };
}

// Extract exact H.264 SPS profile/compatibility/level from MP4 avcC box (e.g. avc1.4D401F).
function extractAvcCodecString(bytes: Uint8Array): string {
    for (let i = 0; i + 8 <= bytes.length; i++) {
        if (bytes[i] === 0x61 && bytes[i + 1] === 0x76 && bytes[i + 2] === 0x63 && bytes[i + 3] === 0x43) {
            let version = bytes[i + 4];
            let profile = bytes[i + 5];
            let compat = bytes[i + 6];
            let level = bytes[i + 7];
            if (version === 1 && profile > 0 && level > 0) {
                const h = (n: number) => n.toString(16).toUpperCase().padStart(2, "0");
                return "avc1." + h(profile) + h(compat) + h(level);
            }
        }
    }
    return null;
}

// Extract MP4 video codec parameter candidates from avcC / hvcC / vpcC / av1C config boxes.
function extractMp4CodecCandidates(bytes: Uint8Array): string[] {
    const findTag = (tag: string) => {
        for (let i = 0; i + 20 <= bytes.length; i++) {
            if (bytes[i] === tag.charCodeAt(0) && bytes[i + 1] === tag.charCodeAt(1) &&
                bytes[i + 2] === tag.charCodeAt(2) && bytes[i + 3] === tag.charCodeAt(3))
                return i;
        }
        return -1;
    };
    let avcPos = findTag("avcC");
    if (avcPos >= 0) {
        let c = extractAvcCodecString(bytes.subarray(avcPos));
        return c ? [c] : ["avc1.4D4028", "avc1.4D401F"];
    }
    let hevcPos = findTag("hvcC");
    if (hevcPos >= 0) {
        let profileByte = bytes[hevcPos + 5];
        let idc = profileByte & 0x1f;
        let tier = (profileByte & 0x20) ? "H" : "L";
        let level = bytes[hevcPos + 16];
        let compFirst = bytes[hevcPos + 6].toString(16);
        let level2 = level || 120;
        return [
            `hvc1.${idc || 1}.${compFirst || "6"}.${tier}${level2}`,
            `hvc1.${idc || 1}.6.${tier}${level2}`,
            "hvc1.1.6.L93.B0",
            "hvc1.1.6.L120.B0",
            "hvc1.1.L120.B0",
            "hvc1",
        ];
    }
    let vp9Pos = findTag("vpcC");
    if (vp9Pos >= 0)
        return ["vp09.00.10.08", "vp09.00.41.08", "vp09"];
    let av1Pos = findTag("av1C");
    if (av1Pos >= 0)
        return ["av01.0.10M.08", "av01.0.08M.08", "av01"];
    return null;
}

let video_stream_stats = {
    backlog_ms: 0,
    queued_segments: 0,
    catchup_seeks: 0,
    restarts: 0,
    playback_rate: 1,
};

function handle_messages(
    webSocket: WebSocket,
    video: HTMLVideoElement,
    onConfigOk: Function,
    onConfigError: Function,
    onCapturableList: Function,
) {
    let mediaSource: any = null;
    let sourceBuffer: SourceBuffer = null;
    let queue: any[] = [];
    let objectUrl: string = null;
    let streamGen = 0;
    let lastSeekMs = -100000;
    let lastRestartMs = -100000;
    let initCodecList: string[] = null;
    let attachSourceBuffer: (() => void) = null;
    let backlogOut = document.getElementById("buffer_latency") as HTMLOutputElement;
    const MAX_RETAINED_BEHIND_SEC = 4.0;

    function requestStreamRestart(reason: string) {
        let now = performance.now();
        if (now - lastRestartMs < 3000)
            return;
        lastRestartMs = now;
        queue = [];
        video_stream_stats.restarts += 1;
        log(LogLevel.WARN, "Restarting video stream to recover low-latency playback: " + reason);
        if (webSocket.readyState == WebSocket.OPEN)
            webSocket.send('"RestartVideo"');
    }

    function safeBufferedEnd(): number {
        try {
            if (!sourceBuffer || !mediaSource || mediaSource.readyState != "open")
                return -1;
            let b = sourceBuffer.buffered;
            if (!b || b.length == 0)
                return 0;
            return b.end(b.length - 1);
        } catch (_) {
            return -1;
        }
    }

    function upd_buf() {
        if (sourceBuffer == null || mediaSource == null || mediaSource.readyState != "open")
            return;
        try {
            if (sourceBuffer.updating)
                return;

            // Prune old ranges safely behind the playhead (one async remove per update cycle).
            let b = sourceBuffer.buffered;
            let cutoff = video.currentTime - MAX_RETAINED_BEHIND_SEC;
            if (cutoff > 0 && b.length > 0) {
                for (let i = 0; i < b.length; i++) {
                    let start = b.start(i);
                    let end = b.end(i);
                    let removeEnd = Math.min(end, cutoff);
                    if (start < removeEnd - 0.05) {
                        sourceBuffer.remove(start, removeEnd);
                        return;
                    }
                }
            }

            if (queue.length > 0) {
                sourceBuffer.appendBuffer(queue.shift());
                diagAppended += 1;
            }
        } catch (err) {
            // SourceBuffer can become detached/invalid mid-frame when MediaSource closes.
            log(LogLevel.WARN, "MSE 缓冲操作已安全跳过（SourceBuffer 状态切换）: " + String(err));
        }
    }

    video.onerror = () => {
        if (!video.error)
            return; // Ignore stale/empty resource notifications from previous streams.
        let code = video.error.code;
        let msg = video.error.message || "decode error";
        log(LogLevel.ERROR, `视频解码失败 code=${code} message=${msg}（仅当前流错误）`);
    };

    function start_new_stream() {
        // Clear old stream errors from on-page log panel so stale failures never mislead diagnosis.
        if (log_pre) {
            log_pre.textContent = "";
            no_log_messages = true;
            log(LogLevel.INFO, "已开始新视频流（已清空旧流日志）");
        }
        streamGen += 1;
        let gen = streamGen;
        queue = [];
        initCodecList = null;
        sourceBuffer = null;
        if (mediaSource != null && mediaSource.readyState == "open") {
            try { mediaSource.endOfStream(); } catch (_) { }
        }
        let MS = window.ManagedMediaSource ? window.ManagedMediaSource : window.MediaSource;
        let nextSource = new MS();
        mediaSource = nextSource;
        let nextUrl = URL.createObjectURL(nextSource);
        let prevUrl = objectUrl;
        objectUrl = nextUrl;
        video.src = nextUrl;
        if (prevUrl != null)
            URL.revokeObjectURL(prevUrl);

        nextSource.addEventListener("sourceopen", (_) => {
            if (gen != streamGen || mediaSource != nextSource || nextSource.readyState != "open")
                return;
            attachSourceBuffer = () => {
                if (sourceBuffer != null || !initCodecList || gen != streamGen || nextSource.readyState != "open")
                    return;
                let candidates = initCodecList.map((c) => 'video/mp4; codecs="' + c + '"');
                let mimeType = candidates[0];
                if (typeof MS.isTypeSupported === "function") {
                    let supported = candidates.filter((c) => MS.isTypeSupported(c));
                    if (supported.length == 0) {
                        log(LogLevel.ERROR, `当前浏览器 MSE 不支持此编码格式（首选 codec=${initCodecList[0]}），请把「编码格式」改回 H.264 或尝试 HEVC`);
                        return;
                    }
                    mimeType = supported[0];
                }
                try {
                    sourceBuffer = nextSource.addSourceBuffer(mimeType);
                    log(LogLevel.INFO, "MSE addSourceBuffer MIME: " + mimeType + " (codec=" + initCodecList[0] + ")");
                } catch (err) {
                    log(LogLevel.ERROR, "addSourceBuffer failed for " + mimeType + ": " + err);
                    return;
                }
                sourceBuffer.addEventListener("updateend", upd_buf);
                sourceBuffer.addEventListener("error", (ev) => log(LogLevel.ERROR, "SourceBuffer media error (MIME=" + mimeType + ") event=" + String(ev && ev.type) + " video.error=" + (video.error ? video.error.code + ":" + video.error.message : "null") + " readyState=" + video.readyState + " videoSize=" + video.videoWidth + "x" + video.videoHeight));
                upd_buf();
            };
            if (initCodecList)
                attachSourceBuffer();
        });
    }

    // Periodic backlog controller + playhead stall self-heal (even when readyState < 2).
    let lastProgressT = -1;
    let lastProgressWallMs = performance.now();
    let catchupTimer = window.setInterval(() => {
        if (currentSocket !== webSocket)
            return;
        let now = performance.now();
        if (video.currentTime > lastProgressT + 0.03) {
            lastProgressT = video.currentTime;
            lastProgressWallMs = now;
        }
        if (sourceBuffer == null || mediaSource == null || mediaSource.readyState != "open")
            return;
        if (video.paused || document.hidden)
            return;
        let bufferedEnd = safeBufferedEnd();
        if (bufferedEnd <= 0)
            return;
        let backlogSec = bufferedEnd - video.currentTime;
        // Safari occasionally stalls its decoder at a timestamp with readyState=1 and no error event.
        // If playhead has not advanced for 2.5s while buffered frames exist ahead, jump to live edge.
        if (now - lastProgressWallMs > 2500 && backlogSec > 0.4 && (now - lastSeekMs >= 2000 || now < lastSeekMs)) {
            let stuckAt = video.currentTime;
            let target = Math.max(stuckAt, bufferedEnd - 0.05);
            lastSeekMs = now;
            lastProgressWallMs = now;
            try {
                video.playbackRate = 1.0;
                video.currentTime = target;
                log(LogLevel.WARN, `播放头停滞自动恢复：从 ${stuckAt.toFixed(2)}s 跳到直播前沿 ${target.toFixed(2)}s（原积压 ${Math.round(backlogSec * 1000)}ms）`);
            } catch (e) {
                log(LogLevel.ERROR, "播放头自愈 seek 异常: " + e);
            }
            return;
        }
        if (video.readyState < 2)
            return;
        let aggressive = settings ? settings.check_aggressive_seek.checked : true;
        let decision = evaluateVideoCatchUp(
            video.currentTime,
            bufferedEnd,
            video.readyState,
            aggressive,
            queue.length,
            now,
            lastSeekMs,
        );
        video_stream_stats.backlog_ms = decision.backlogMs;
        video_stream_stats.queued_segments = queue.length;
        video_stream_stats.playback_rate = decision.playbackRate;
        if (backlogOut != null)
            backlogOut.value = decision.backlogMs + " ms";

        if (!sourceBuffer.updating) {
            if (decision.mode == "seek" && isFinite(decision.targetTime)) {
                video.currentTime = decision.targetTime;
                lastSeekMs = now;
                video_stream_stats.catchup_seeks += 1;
            } else if (video.playbackRate != decision.playbackRate) {
                video.playbackRate = decision.playbackRate;
            }
        }
        // No automatic RestartVideo from timer loop.
    }, 100);
    let diagChunks = 0, diagBytes = 0, diagAppended = 0;
    const heartbeatTimer = window.setInterval(() => {
        if (currentSocket !== webSocket)
            return;
        let actualOut = document.getElementById("actual_resolution");
        if (actualOut && video.videoWidth > 0 && video.videoHeight > 0) {
            actualOut.textContent = `${video.videoWidth} × ${video.videoHeight}（${formatAspectRatio(video.videoWidth, video.videoHeight)}）`;
        }
        if (webSocket.readyState != WebSocket.OPEN)
            return;
        let be = safeBufferedEnd();
        if (be < 0)
            return;
        forwardClientLog(
            `MSE_STAT rxChunks=${diagChunks} rxKB=${Math.round(diagBytes / 1024)} appended=${diagAppended} q=${queue.length} upd=${sourceBuffer ? sourceBuffer.updating : "none"} t=${video.currentTime.toFixed(2)} bufEnd=${be.toFixed(2)} ready=${video.readyState} paused=${video.paused} vSize=${video.videoWidth}x${video.videoHeight}`
        );
    }, 10000);
    window.addEventListener("unload", () => {
        window.clearInterval(catchupTimer);
        window.clearInterval(heartbeatTimer);
    }, { once: true });

    webSocket.onmessage = (event: MessageEvent) => {
        if (currentSocket !== webSocket)
            return;
        if (typeof event.data == "string") {
            let msg = JSON.parse(event.data);
            if (typeof msg == "string") {
                if (msg == "NewVideo") {
                    start_new_stream();
                } else if (msg == "ConfigOk") {
                    onConfigOk();
                }
            } else if (typeof msg == "object") {
                if ("CapturableList" in msg)
                    onCapturableList(msg["CapturableList"]);
                else if ("Error" in msg)
                    log(LogLevel.WARN, String(msg["Error"]));
                else if ("ConfigError" in msg) {
                    onConfigError(msg["ConfigError"]);
                } else if ("CustomInputAreas" in msg) {
                    settings.custom_input_areas = msg["CustomInputAreas"];
                    settings.checks.get("enable_custom_input_areas").checked = true;
                    settings.save_settings();
                }
            }

            return;
        }

        // Video fragment: derive codec params from MP4 init box (avcC/hvcC/vpcC/av1C) before SourceBuffer.
        if (!initCodecList) {
            let bytes = event.data instanceof Uint8Array ? event.data : new Uint8Array(event.data);
            let codecs = extractMp4CodecCandidates(bytes);
            if (codecs && codecs.length > 0) {
                initCodecList = codecs;
                if (attachSourceBuffer)
                    attachSourceBuffer();
            }
        }
        // Append in order (H.264 reference chain stays intact); never auto-restart stream here.
        diagChunks += 1;
        diagBytes += event.data.byteLength || 0;
        hudByteTotal += event.data.byteLength || 0;
        queue.push(event.data);
        upd_buf();
        frame_count += 1;
    }
    // Return cleanup so closed/replaced sockets never leak intervals across reconnects.
    return () => {
        window.clearInterval(catchupTimer);
        window.clearInterval(heartbeatTimer);
    };
}

function check_apis() {
    let apis = [
        {
            attrs: ["MediaSource", "ManagedMediaSource"],
            msg: "This browser doesn't support MSE/MMS required to playback video stream, try upgrading!"
        },
        {
            attrs: ["PointerEvent"],
            msg: "This browser doesn't support PointerEvents, input will not work, try upgrading!"
        },
    ];

    outer:
    for (let d of apis) {
        for (let attr of d.attrs) {
            if (attr in window) {
                continue outer;
            }
        }
        log(LogLevel.ERROR, d.msg);
    }
}

// Simple, leak-free drag bound ONLY to the handle element (no global window listeners left behind).
function makeOverlayDraggable(panel: HTMLElement, handle: HTMLElement, storageKey: string) {
    if (!panel || !handle)
        return;
    try {
        let saved = JSON.parse(localStorage.getItem(storageKey) || "null");
        if (saved && isFinite(saved.x) && isFinite(saved.y)) {
            panel.style.left = Math.max(0, Math.min(window.innerWidth - 60, saved.x)) + "px";
            panel.style.top = Math.max(0, Math.min(window.innerHeight - 40, saved.y)) + "px";
            panel.style.right = "auto";
            panel.style.bottom = "auto";
        }
    } catch (_) { }

    let cleanupFns: Array<() => void> = [];
    handle.addEventListener("pointerdown", (e: PointerEvent) => {
        if ((e.target as HTMLElement).tagName === "BUTTON")
            return;
        e.preventDefault();
        e.stopPropagation();

        // Clean any previous unfinished drag before starting a new one.
        for (let fn of cleanupFns) fn();
        cleanupFns = [];

        let rect = panel.getBoundingClientRect();
        let sx = e.clientX, sy = e.clientY, ox = rect.left, oy = rect.top;
        let moved = false;

        const onMove = (ev: PointerEvent) => {
            if (ev.pointerId !== e.pointerId) return;
            let dx = ev.clientX - sx, dy = ev.clientY - sy;
            if (Math.abs(dx) + Math.abs(dy) > 4)
                moved = true;
            let nx = Math.max(0, Math.min(window.innerWidth - 56, ox + dx));
            let ny = Math.max(0, Math.min(window.innerHeight - 32, oy + dy));
            panel.style.left = nx + "px";
            panel.style.top = ny + "px";
            panel.style.right = "auto";
            panel.style.bottom = "auto";
        };
        const onEnd = (ev: PointerEvent) => {
            for (let fn of cleanupFns) fn();
            cleanupFns = [];
            if (moved) {
                try {
                    let r = panel.getBoundingClientRect();
                    localStorage.setItem(storageKey, JSON.stringify({ x: r.left, y: r.top }));
                } catch (_) { }
            }
        };
        const onCancelEvent = (ev: Event) => { e.preventDefault(); e.stopPropagation(); };

        handle.addEventListener("pointermove", onMove);
        handle.addEventListener("pointerup", onEnd);
        handle.addEventListener("pointercancel", onEnd);
        handle.addEventListener("lostpointercapture", onEnd);
        handle.addEventListener("click", onCancelEvent);
        cleanupFns.push(() => handle.removeEventListener("pointermove", onMove));
        cleanupFns.push(() => handle.removeEventListener("pointerup", onEnd));
        cleanupFns.push(() => handle.removeEventListener("pointercancel", onEnd));
        cleanupFns.push(() => handle.removeEventListener("lostpointercapture", onEnd));
        cleanupFns.push(() => {
            handle.removeEventListener("click", onCancelEvent);
            window.setTimeout(() => { }, 0);
        });
        try { handle.setPointerCapture(e.pointerId); } catch (_) { }
    });
}

const MOD_KEY_INFO: { [k: string]: { code: string, key: string } } = {
    Shift: { code: "ShiftLeft", key: "Shift" },
    Ctrl: { code: "ControlLeft", key: "Control" },
    Alt: { code: "AltLeft", key: "Alt" },
};

function releaseAllLatchedModifiers(sendUp: boolean) {
    for (let name of latchedMods.slice()) {
        let info = MOD_KEY_INFO[name];
        if (info && sendUp)
            sendModKeyEvent("up", info.code, info.key);
    }
    latchedMods = [];
    let mods = document.querySelectorAll(".tb-mod.tb-active");
    mods.forEach((el) => el.classList.remove("tb-active"));
}

let pseudoFsActive = false;
let pullTrack = { active: false, startY: 0, startX: 0, touchType: "" };

// Pure gesture predicate for custom pseudo-fullscreen pull-down exit.
function shouldExitOnTopPull(startY: number, dx: number, dy: number, touchType: string, enabled: boolean, fsActive: boolean): boolean {
    if (!enabled || !fsActive)
        return false;
    if (touchType === "stylus")
        return false; // Apple Pencil downward strokes NEVER exit fullscreen.
    if (startY > 120 || dy < 100)
        return false; // Must start near top of screen and pull down clearly.
    return Math.abs(dx) < Math.max(60, dy * 0.6);
}

function nativeFullscreenPreferred(): boolean {
    return !!(settings && settings.checks.get("use_native_fullscreen") && settings.checks.get("use_native_fullscreen").checked);
}

function updateFullscreenButtonText() {
    let b = document.getElementById("fullscreen") as HTMLButtonElement;
    if (!b) return;
    let active = nativeFullscreenPreferred() ? !!document.fullscreenElement : pseudoFsActive;
    b.textContent = active ? "退出全屏" : "切换全屏";
}

function refreshAfterFsToggle() {
    pointer_rect_cache = null;
    window.setTimeout(() => {
        pointer_rect_cache = null;
        stretch_video();
        if (window.onresize)
            window.onresize(new Event("resize") as any);
    }, 60);
}

function togglePseudoFullscreen() {
    pseudoFsActive = !pseudoFsActive;
    let m = document.getElementById("main");
    if (m) m.classList.toggle("pseudo-fs", pseudoFsActive);
    document.body.classList.toggle("pseudo-fs-body", pseudoFsActive);
    updateFullscreenButtonText();
    refreshAfterFsToggle();
}

function applyPullDownExitSetting() {
    let allow = !!(settings && settings.checks.get("pulldown_exit_fullscreen") && settings.checks.get("pulldown_exit_fullscreen").checked);
    document.documentElement.classList.toggle("allow-pulldown-exit", allow);
}

function setupPullDownGuard() {
    applyPullDownExitSetting();
    let cb = settings.checks.get("pulldown_exit_fullscreen");
    if (cb) cb.onchange = () => { settings.save_settings(); applyPullDownExitSetting(); };
    let ncb = settings.checks.get("use_native_fullscreen");
    if (ncb) ncb.onchange = () => { settings.save_settings(); updateFullscreenButtonText(); };

    document.addEventListener("touchstart", (e: TouchEvent) => {
        if (e.touches.length === 0) return;
        let target = e.target as HTMLElement;
        if (target && target.closest && target.closest("#settings")) {
            pullTrack.active = false;
            return;
        }
        let t = e.touches[0];
        pullTrack = { active: true, startY: t.clientY, startX: t.clientX, touchType: (t as any).touchType || "" };
    }, { passive: true, capture: true });

    document.addEventListener("touchmove", (e: TouchEvent) => {
        if (!pullTrack.active || e.touches.length !== 1) return;
        let t = e.touches[0];
        let dy = t.clientY - pullTrack.startY;
        let dx = t.clientX - pullTrack.startX;
        // In pseudo fullscreen, pull-down exit is controlled 100% by our checkbox and ignores stylus.
        if (!nativeFullscreenPreferred()) {
            let allow = !!(settings && settings.checks.get("pulldown_exit_fullscreen") && settings.checks.get("pulldown_exit_fullscreen").checked);
            if (shouldExitOnTopPull(pullTrack.startY, dx, dy, pullTrack.touchType, allow, pseudoFsActive)) {
                pullTrack.active = false;
                togglePseudoFullscreen();
            }
            return;
        }
    }, { passive: false, capture: true });

    for (let ev of ["touchend", "touchcancel"]) {
        document.addEventListener(ev, () => { pullTrack.active = false; }, { passive: true, capture: true });
    }
}

function setupP3Overlays() {
    setupPullDownGuard();
    let toolbar = document.getElementById("floating_toolbar");
    if (!toolbar)
        return;

    let applyVis = () => {
        let tbCb = settings.checks.get("show_toolbar");
        toolbar.style.display = !tbCb || tbCb.checked ? "block" : "none";
    };
    applyVis();

    let tbShowCb = settings.checks.get("show_toolbar");
    if (tbShowCb) tbShowCb.onchange = () => { settings.save_settings(); applyVis(); };
    let geCb = settings.checks.get("gesture_enabled");
    if (geCb) geCb.onchange = () => {
        settings.save_settings();
        if (!geCb.checked && gestureReleaseHook)
            gestureReleaseHook();
    };
    let guCb = settings.checks.get("gesture_tap_undo");
    if (guCb) guCb.onchange = () => settings.save_settings();

    // Collapse toggle for toolbar.
    let tbBody = document.getElementById("tb_body");
    let tbBtn = document.getElementById("tb_collapse") as HTMLButtonElement;
    if (tbBtn && tbBody) {
        try {
            if (localStorage.getItem("p3_tb_collapsed") === "1") {
                toolbar.classList.add("collapsed");
                tbBody.style.display = "none";
                tbBtn.textContent = "＋";
            }
        } catch (_) { }
        tbBtn.onpointerdown = (e) => e.stopPropagation();
        tbBtn.onclick = (e) => {
            e.preventDefault();
            e.stopPropagation();
            let collapsed = toolbar.classList.toggle("collapsed");
            tbBody.style.display = collapsed ? "none" : "";
            tbBtn.textContent = collapsed ? "＋" : "－";
            try { localStorage.setItem("p3_tb_collapsed", collapsed ? "1" : "0"); } catch (_) { }
        };
    }

    makeOverlayDraggable(toolbar, document.getElementById("tb_head"), "p3_tb_pos_v2");

    for (let evType of ["pointerdown", "pointerup", "pointermove", "pointercancel"]) {
        toolbar.addEventListener(evType, (e) => e.stopPropagation());
    }

    let tbHideBtn = document.getElementById("tb_hide") as HTMLButtonElement;
    if (tbHideBtn) tbHideBtn.onclick = (e) => {
        e.preventDefault();
        e.stopPropagation();
        let cb = settings.checks.get("show_toolbar");
        if (cb) { cb.checked = false; settings.save_settings(); }
        applyVis();
    };

    let specs: { [k: string]: { code: string, key: string, ctrl?: boolean, shift?: boolean } } = {
        undo: { code: "KeyZ", key: "z", ctrl: true },
        redo: { code: "KeyZ", key: "z", ctrl: true, shift: true },
        brush: { code: "KeyB", key: "b" },
        eraser: { code: "KeyE", key: "e" },
    };
    toolbar.querySelectorAll(".tb-btn").forEach((node) => {
        let b = node as HTMLButtonElement;
        b.onpointerdown = (e) => {
            e.preventDefault();
            e.stopPropagation();
            b.classList.add("tb-tap");
            window.setTimeout(() => b.classList.remove("tb-tap"), 120);
            let act = b.getAttribute("data-action");
            let mod = b.getAttribute("data-mod");
            if (act && specs[act]) {
                sendShortcutAction(specs[act].code, specs[act].key, specs[act]);
            } else if (mod && MOD_KEY_INFO[mod]) {
                let info = MOD_KEY_INFO[mod];
                if (latchedMods.indexOf(mod) >= 0) {
                    sendModKeyEvent("up", info.code, info.key);
                    latchedMods = latchedMods.filter((m) => m !== mod);
                    b.classList.remove("tb-active");
                } else {
                    sendModKeyEvent("down", info.code, info.key);
                    latchedMods.push(mod);
                    b.classList.add("tb-active");
                }
            }
        };
    });

    window.addEventListener("blur", () => releaseAllLatchedModifiers(true));

    // Side-panel bitrate display (integrated into existing settings statistics, no duplicate HUD).
    let lastBytes = hudByteTotal, lastT = performance.now();
    window.setInterval(() => {
        let now = performance.now();
        let dt = Math.max(0.1, (now - lastT) / 1000);
        let mbps = Math.max(0, (hudByteTotal - lastBytes) * 8 / dt / 1000000);
        lastBytes = hudByteTotal;
        lastT = now;
        let el = document.getElementById("side_bitrate");
        if (el) el.textContent = mbps.toFixed(1) + " Mbps";
    }, 1000);
}

function init() {
    check_apis();

    let video = document.getElementById("video") as HTMLVideoElement;
    let canvas = document.getElementById("canvas") as HTMLCanvasElement;
    debug_overlay = document.getElementById("debug_overlay");

    // Settings handlers now use safe socket sends, so constructing before first socket is safe.
    settings = new Settings(null);

    video.oncontextmenu = function(event) {
        event.preventDefault();
        event.stopPropagation();
        return false;
    };
    canvas.oncontextmenu = function(event) {
        event.preventDefault();
        event.stopPropagation();
        return false;
    };

    let toggle_fullscreen_btn = document.getElementById("fullscreen") as HTMLButtonElement;
    if (toggle_fullscreen_btn) {
        toggle_fullscreen_btn.onclick = () => {
            if (!nativeFullscreenPreferred()) {
                togglePseudoFullscreen();
            } else if (document.exitFullscreen) {
                if (!document.fullscreenElement)
                    document.body.requestFullscreen({ navigationUI: "hide" });
                else
                    document.exitFullscreen();
            } else {
                // Fallback if platform lacks native Fullscreen API: still use our CSS pseudo fullscreen.
                togglePseudoFullscreen();
            }
        };
        document.addEventListener("fullscreenchange", () => { updateFullscreenButtonText(); refreshAfterFsToggle(); });
        updateFullscreenButtonText();
    }

    setupP3Overlays();

    // Phase 3 connection state machine (no page reload on disconnect/reconnect).
    let wsProtocol = document.location.protocol == "https:" ? "wss://" : "ws://";
    let wsHost = window.location.hostname;
    if (wsHost.indexOf(":") >= 0 && wsHost.charAt(0) != "[")
        wsHost = "[" + wsHost + "]";
    let wsPort = window.location.port || (document.location.protocol == "https:" ? "443" : "80");
    let wsUrl = wsProtocol + wsHost + ":" + wsPort + "/ws" + window.location.search;

    let reconnectAttempt = 0;
    let connectFailures = 0;
    let reconnectTimer: number = null;
    let currentCleanupTimers: (() => void) = null;
    let reconnectScheduled = false;
    let manualClose = false;
    let banner = document.getElementById("conn_banner");
    let bannerText = document.getElementById("conn_banner_text");
    let retryBtn = document.getElementById("btn_reconnect_now") as HTMLButtonElement;
    let spinner = document.getElementById("conn_spinner") as HTMLElement;

    // connecting=true -> blue quiet auto-reconnect pill (no manual button).
    // connecting=false -> red alert after threshold failures, manual retry button visible.
    function setBanner(text: string, connecting: boolean, showRetry: boolean) {
        if (banner) {
            banner.classList.remove("hide");
            banner.classList.toggle("connecting", connecting);
        }
        if (bannerText)
            bannerText.textContent = text;
        if (retryBtn)
            retryBtn.style.display = showRetry ? "" : "none";
        // Spinner rotates only while auto-reconnect is actively working; hidden when awaiting manual click.
        if (spinner)
            spinner.style.display = showRetry ? "none" : "inline-block";
    }
    function hideBanner() {
        if (banner) banner.classList.add("hide");
        if (retryBtn) retryBtn.style.display = "none";
    }

    const RETRY_BUTTON_THRESHOLD = 5;

    function scheduleReconnect(ws: WebSocket, reason: string) {
        if (manualClose || currentSocket !== ws)
            return;
        if (reconnectScheduled)
            return; // Latch: onerror + onclose count only once per failed socket.
        reconnectScheduled = true;
        if (currentCleanupTimers) { try { currentCleanupTimers(); } catch (_) { } currentCleanupTimers = null; }
        connectFailures += 1;
        releaseAllLatchedModifiers(false);
        if (gestureReleaseHook)
            gestureReleaseHook();

        let delay = reconnectBackoffDelayMs(reconnectAttempt);
        reconnectAttempt += 1;
        let delayText = (delay / 1000).toFixed(delay < 2000 ? 1 : 0);

        if (connectFailures >= RETRY_BUTTON_THRESHOLD) {
            setBanner(`暂未连上电脑服务（已自动尝试 ${connectFailures} 次），可点右侧重试`, false, true);
        } else {
            setBanner(`正在重新连接电脑，请稍候…（${delayText} 秒后自动再试）`, true, false);
        }
        reconnectTimer = window.setTimeout(() => {
            reconnectTimer = null;
            connectOnce("auto");
        }, delay);
    }

    function connectOnce(reason: string) {
        if (manualClose)
            return;
        if (reason === "manual") {
            reconnectAttempt = 0;
            connectFailures = 0;
        }
        if (reconnectTimer !== null) {
            window.clearTimeout(reconnectTimer);
            reconnectTimer = null;
        }
        if (currentCleanupTimers) { try { currentCleanupTimers(); } catch (_) { } currentCleanupTimers = null; }
        reconnectScheduled = false;
        setBanner(connectFailures > 0 ? "正在重新连接电脑，请稍候…" : "正在连接电脑服务…", true, false);

        let oldWs = currentSocket;
        let ws = new WebSocket(wsUrl);
        currentSocket = ws;
        log_socket_ref = ws;
        ws.binaryType = "arraybuffer";
        if (oldWs) {
            try { oldWs.onclose = null; oldWs.onerror = null; oldWs.close(); } catch (_) { }
        }

        currentCleanupTimers = handle_messages(ws, video, () => {
            if (currentSocket !== ws)
                return;
            ensureInputHandlers(ws);
        }, (err) => {
            if (currentSocket === ws)
                log(LogLevel.ERROR, "配置错误: " + String(err));
        }, (window_names) => {
            if (currentSocket === ws)
                settings.onCapturableList(window_names);
        });

        // Explicit 5s handshake timeout: silent SYN drops (firewall) never leave ws stuck in CONNECTING.
        let handshakeTimer: number = window.setTimeout(() => {
            if (currentSocket !== ws || manualClose || reconnectScheduled)
                return;
            if (ws.readyState === WebSocket.OPEN)
                return;
            try { ws.onerror = null; ws.close(); } catch (_) { }
            scheduleReconnect(ws, "连接超时");
        }, 5000);

        ws.onopen = () => {
            if (currentSocket !== ws || manualClose)
                return;
            window.clearTimeout(handshakeTimer);
            reconnectAttempt = 0;
            connectFailures = 0; // Reset failure counter on successful handshake.
            reconnectScheduled = false;
            hideBanner();
            settings.webSocket = ws;
            if (pointerHandlerInst) pointerHandlerInst.webSocket = ws;
            if (keyboardHandlerInst) keyboardHandlerInst.webSocket = ws;
            wsSendSafe(ws, '"GetCapturableList"');
            if (!settings.video_enabled())
                wsSendSafe(ws, '"PauseVideo"');
            settings.send_server_config();

            let ua = navigator.userAgent;
            let envText = `Connected ${reason} UA=${ua} codecFamily=${settings.codec_family_input ? settings.codec_family_input.value : "h264"}`;
            forwardClientLog("INFO: " + envText);
        };
        ws.onerror = () => {
            if (currentSocket !== ws) return;
            scheduleReconnect(ws, "网络异常");
        };
        ws.onclose = () => {
            window.clearTimeout(handshakeTimer);
            if (currentSocket !== ws) return;
            scheduleReconnect(ws, "连接关闭");
        };
    }

    let btnNow = document.getElementById("btn_reconnect_now") as HTMLButtonElement;
    if (btnNow) btnNow.onclick = (e) => {
        e.preventDefault();
        e.stopPropagation();
        reconnectAttempt = 0;
        connectOnce("manual");
    };

    document.addEventListener("visibilitychange", () => {
        if (document.hidden) {
            wsSendSafe(currentSocket, '"PauseVideo"');
        } else {
            if (!currentSocket || currentSocket.readyState !== WebSocket.OPEN) {
                reconnectAttempt = 0;
                connectOnce("visibility");
            } else if (settings.video_enabled()) {
                wsSendSafe(currentSocket, '"ResumeVideo"');
            }
        }
    });
    window.addEventListener("online", () => {
        if (!currentSocket || currentSocket.readyState !== WebSocket.OPEN) {
            reconnectAttempt = 0;
            connectOnce("online");
        }
    });

    window.onresize = () => {
        pointer_rect_cache = null;
        stretch_video();
        canvas.width = window.innerWidth * window.devicePixelRatio;
        canvas.height = window.innerHeight * window.devicePixelRatio;
        settings.scale_video_output.value = resolutionPresetBoxText(Number(settings.scale_video_input.value));
    };
    for (let evt of ["orientationchange", "fullscreenchange"]) {
        window.addEventListener(evt, () => { pointer_rect_cache = null; window.setTimeout(() => stretch_video(), 120); });
    }
    document.addEventListener("fullscreenchange", () => { pointer_rect_cache = null; window.setTimeout(() => stretch_video(), 120); });
    window.addEventListener("scroll", () => { pointer_rect_cache = null; }, true);
    video.controls = false;
    video.disableRemotePlayback = true;
    video.onloadedmetadata = () => { pointer_rect_cache = null; stretch_video(); };
    video.onloadeddata = () => { pointer_rect_cache = null; stretch_video(); };

    window.addEventListener("beforeunload", () => {
        manualClose = true;
        releaseAllLatchedModifiers(false);
        if (currentSocket) { try { currentSocket.close(); } catch (_) { } }
    });

    connectOnce("initial");
    frame_rate_stats();
}

// object-fit: fill; <-- this is unfortunately not supported on iOS, so we use the following
// workaround
function stretch_video() {
    let video = document.getElementById("video") as HTMLVideoElement;
    if (settings.stretched_video()) {
        video.style.transform = "scaleX(" + document.body.clientWidth / video.clientWidth + ") scaleY(" + document.body.clientHeight / video.clientHeight + ")";
    } else {
        let scale = Math.min(document.body.clientWidth / video.clientWidth, document.body.clientHeight / video.clientHeight);
        video.style.transform = "scale(" + scale + ")";
    }
}
