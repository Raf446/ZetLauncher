// Lightweight HTML5 Gamepad API controller poller for ZetLauncher.
// Supports DualShock 4 / DualSense, Xbox, and DS4Windows XInput controllers in WebView2.

export type GamepadDirection = "left" | "right" | "up" | "down";

export interface GamepadCallbacks {
  onMove: (dir: GamepadDirection) => void;
  onConfirm: () => void;
  onBack: () => void;
  onFavorite: () => void;
  onPrevFilter: () => void;
  onNextFilter: () => void;
  onConnectionChange: (connected: boolean, controllerId: string) => void;
}

const STICK_DEADZONE = 0.55;
const INITIAL_REPEAT_DELAY_MS = 270;
const HOLD_REPEAT_INTERVAL_MS = 215;

export function installGamepadController(callbacks: GamepadCallbacks): () => void {
  if (typeof window === "undefined" || typeof navigator === "undefined" || !("getGamepads" in navigator)) {
    return () => {};
  }

  let rafId: number | null = null;
  let connected = false;
  let connectedId = "";

  let activeDir: GamepadDirection | null = null;
  let nextDirRepeatAt = 0;

  // Rising-edge button memory: 0=A/Cross, 1=B/Circle, 3=Y/Triangle, 4=L1/LB, 5=R1/RB
  const prevButtons: Record<number, boolean> = {
    0: false,
    1: false,
    3: false,
    4: false,
    5: false,
  };

  function readConnectedGamepads(): Gamepad[] {
    try {
      const raw = navigator.getGamepads();
      if (!raw) return [];
      const list: Gamepad[] = [];
      for (const pad of raw) {
        if (pad && pad.connected) {
          list.push(pad);
        }
      }
      return list;
    } catch {
      return [];
    }
  }

  function updateConnectionStatus(pads: Gamepad[]): void {
    const isNowConnected = pads.length > 0;
    const primaryId = pads[0]?.id ?? "";
    if (isNowConnected !== connected || (isNowConnected && primaryId !== connectedId)) {
      connected = isNowConnected;
      connectedId = primaryId;
      callbacks.onConnectionChange(connected, connectedId);
    }
  }

  function isPressed(pad: Gamepad, index: number): boolean {
    const btn = pad.buttons[index];
    if (!btn) return false;
    return btn.pressed || btn.value > 0.6;
  }

  function readDirection(pads: Gamepad[]): GamepadDirection | null {
    for (const pad of pads) {
      const axX = pad.axes[0] ?? 0;
      const axY = pad.axes[1] ?? 0;

      if (isPressed(pad, 14) || axX < -STICK_DEADZONE) return "left";
      if (isPressed(pad, 15) || axX > STICK_DEADZONE) return "right";
      if (isPressed(pad, 12) || axY < -STICK_DEADZONE) return "up";
      if (isPressed(pad, 13) || axY > STICK_DEADZONE) return "down";
    }
    return null;
  }

  function resetInputState(): void {
    activeDir = null;
    nextDirRepeatAt = 0;
    for (const k of [0, 1, 3, 4, 5]) {
      prevButtons[k] = false;
    }
  }

  function stopPolling(): void {
    if (rafId !== null) {
      window.cancelAnimationFrame(rafId);
      rafId = null;
    }
    resetInputState();
  }

  function tick(now: number): void {
    rafId = null;
    if (document.hidden || !document.hasFocus()) {
      resetInputState();
      return;
    }

    const pads = readConnectedGamepads();
    updateConnectionStatus(pads);
    if (pads.length === 0) {
      resetInputState();
      return;
    }

    // Directional D-Pad / Left Stick with immediate edge fire + controlled hold repeat
    const dir = readDirection(pads);
    if (dir === null) {
      activeDir = null;
      nextDirRepeatAt = 0;
    } else if (dir !== activeDir) {
      activeDir = dir;
      nextDirRepeatAt = now + INITIAL_REPEAT_DELAY_MS;
      callbacks.onMove(dir);
    } else if (now >= nextDirRepeatAt) {
      nextDirRepeatAt = now + HOLD_REPEAT_INTERVAL_MS;
      callbacks.onMove(dir);
    }

    // Rising-edge action buttons across any connected controller
    const b0 = pads.some((p) => isPressed(p, 0));
    const b1 = pads.some((p) => isPressed(p, 1));
    const b3 = pads.some((p) => isPressed(p, 3));
    const b4 = pads.some((p) => isPressed(p, 4));
    const b5 = pads.some((p) => isPressed(p, 5));

    if (b0 && !prevButtons[0]) callbacks.onConfirm();
    if (b1 && !prevButtons[1]) callbacks.onBack();
    if (b3 && !prevButtons[3]) callbacks.onFavorite();
    if (b4 && !prevButtons[4]) callbacks.onPrevFilter();
    if (b5 && !prevButtons[5]) callbacks.onNextFilter();

    prevButtons[0] = b0;
    prevButtons[1] = b1;
    prevButtons[3] = b3;
    prevButtons[4] = b4;
    prevButtons[5] = b5;

    rafId = window.requestAnimationFrame(tick);
  }

  function ensurePollingIfActive(): void {
    if (document.hidden || !document.hasFocus()) return;
    const pads = readConnectedGamepads();
    updateConnectionStatus(pads);
    if (pads.length > 0 && rafId === null) {
      // Seed current held buttons so focusing the window while holding a button doesn't misfire
      for (const k of [0, 1, 3, 4, 5]) {
        prevButtons[k] = pads.some((p) => isPressed(p, k));
      }
      rafId = window.requestAnimationFrame(tick);
    }
  }

  const onGamepadConnected = (): void => {
    ensurePollingIfActive();
  };

  const onGamepadDisconnected = (): void => {
    const pads = readConnectedGamepads();
    updateConnectionStatus(pads);
    if (pads.length === 0) {
      stopPolling();
    }
  };

  const onWindowFocus = (): void => {
    ensurePollingIfActive();
  };

  const onWindowBlur = (): void => {
    stopPolling();
  };

  const onVisibilityChange = (): void => {
    if (document.hidden) {
      stopPolling();
    } else {
      ensurePollingIfActive();
    }
  };

  window.addEventListener("gamepadconnected", onGamepadConnected);
  window.addEventListener("gamepaddisconnected", onGamepadDisconnected);
  window.addEventListener("focus", onWindowFocus);
  window.addEventListener("blur", onWindowBlur);
  document.addEventListener("visibilitychange", onVisibilityChange);

  // Light 1.5s probe while focused & no gamepad yet reported, because Chromium/WebView2
  // sometimes exposes an already-plugged XInput pad in getGamepads() before firing gamepadconnected.
  const discoveryTimer = window.setInterval(() => {
    if (rafId === null && !document.hidden && document.hasFocus()) {
      ensurePollingIfActive();
    }
  }, 1500);

  ensurePollingIfActive();

  return () => {
    stopPolling();
    window.clearInterval(discoveryTimer);
    window.removeEventListener("gamepadconnected", onGamepadConnected);
    window.removeEventListener("gamepaddisconnected", onGamepadDisconnected);
    window.removeEventListener("focus", onWindowFocus);
    window.removeEventListener("blur", onWindowBlur);
    document.removeEventListener("visibilitychange", onVisibilityChange);
  };
}
