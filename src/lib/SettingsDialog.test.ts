import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import SettingsDialog from "./SettingsDialog.svelte";
import { saveSettings } from "./settings";
import {
  DEFAULT_AUTOSTART,
  DEFAULT_SETTINGS,
  type AutostartStatus,
  type Settings,
} from "./types";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));

vi.mock("@tauri-apps/api/core", () => ({ invoke }));

function settings(overrides: Partial<Settings> = {}): Settings {
  return { ...DEFAULT_SETTINGS, ...overrides };
}

/** A promise the test settles itself, so the pending state can be observed. */
function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((done, fail) => {
    resolve = done;
    reject = fail;
  });
  return { promise, resolve, reject };
}

interface DialogOptions {
  settings?: Partial<Settings>;
  /** `null` means the status has not arrived yet. */
  autostart?: AutostartStatus | null;
  autostartReadFailed?: boolean;
  autostartError?: string;
  blocked?: boolean;
  error?: string;
  onAutostart?: (enabled: boolean) => void | Promise<unknown>;
  onSave?: (settings: Settings) => void | Promise<void>;
  onClose?: () => void;
}

async function renderDialog(options: DialogOptions = {}) {
  const view = render(SettingsDialog, {
    props: {
      open: true,
      settings: settings(options.settings),
      autostart:
        options.autostart === undefined
          ? { ...DEFAULT_AUTOSTART }
          : options.autostart,
      autostartReadFailed: options.autostartReadFailed ?? false,
      ready: true,
      blocked: options.blocked ?? false,
      error: options.error ?? "",
      autostartError: options.autostartError ?? "",
      onSave: options.onSave ?? saveSettings,
      onAutostart: options.onAutostart ?? (async () => undefined),
      onClose: options.onClose ?? (() => {}),
      onClosed: () => {},
    },
  });
  // The modal opens in an effect; wait so role queries see the dialog.
  await vi.waitFor(() => {
    expect(document.querySelector("dialog")?.open).toBe(true);
  });
  return view;
}

function dryRunSwitch(): HTMLInputElement {
  return screen.getByRole("checkbox", {
    name: /dry run by default/i,
  }) as HTMLInputElement;
}

function startupSwitch(): HTMLInputElement {
  return screen.getByRole("checkbox", {
    name: /start with windows/i,
  }) as HTMLInputElement;
}

function permanentSwitch(): HTMLInputElement {
  return screen.getByRole("checkbox", {
    name: /permanent delete/i,
  }) as HTMLInputElement;
}

function retentionInput(): HTMLInputElement {
  return screen.getByLabelText(/keep logs/i) as HTMLInputElement;
}

describe("SettingsDialog", () => {
  beforeAll(() => {
    // jsdom has no modal dialog implementation.
    Object.defineProperty(HTMLDialogElement.prototype, "showModal", {
      configurable: true,
      value: function (this: HTMLDialogElement) {
        this.setAttribute("open", "");
      },
    });
    Object.defineProperty(HTMLDialogElement.prototype, "close", {
      configurable: true,
      value: function (this: HTMLDialogElement) {
        this.removeAttribute("open");
      },
    });
  });

  beforeEach(() => {
    invoke.mockReset();
    invoke.mockResolvedValue(undefined);
  });

  afterEach(() => {
    cleanup();
  });

  it("renders the current settings and the portable autostart row", async () => {
    await renderDialog({
      settings: { dry_run_default: true, log_retention_days: 90 },
    });

    expect(dryRunSwitch().checked).toBe(true);
    expect(retentionInput().value).toBe("90");
    expect(screen.getByText("English")).toBeTruthy();

    const startup = startupSwitch();
    expect(startup.disabled).toBe(false);
    expect(startup.getAttribute("aria-disabled")).toBe("true");
    expect(startup.checked).toBe(false);
    expect(
      screen.getByText("Available in the installed build only."),
    ).toBeTruthy();
  });

  it("names the switch after the setting only, never after On or Off", async () => {
    await renderDialog({ autostart: { available: true, enabled: true } });

    const startup = screen.getByRole("checkbox", {
      name: "START WITH WINDOWS",
    });
    expect(startup).toBe(startupSwitch());
    expect(screen.getByText("On")).toBeTruthy();
  });

  it("shows a checking state until the live status arrives", async () => {
    const view = await renderDialog({ autostart: null });

    expect(screen.getByText("Checking...")).toBeTruthy();
    expect(screen.queryByText(/installed build only/i)).toBeNull();
    expect(startupSwitch().getAttribute("aria-disabled")).toBe("true");

    await view.rerender({
      autostart: { available: true, enabled: false },
    });

    await vi.waitFor(() => expect(screen.getByText("Off")).toBeTruthy());
    expect(screen.queryByText("Checking...")).toBeNull();
    expect(startupSwitch().getAttribute("aria-disabled")).toBe("false");
  });

  it("reports an unreadable registry value as unknown, not as off", async () => {
    await renderDialog({ autostart: { available: true, enabled: null } });

    expect(screen.getByText("Unknown")).toBeTruthy();
    expect(screen.getByText("Could not read the startup setting.")).toBeTruthy();
    expect(screen.queryByText("Off")).toBeNull();
    // An unknown value is still toggleable: the write is the retry.
    expect(startupSwitch().getAttribute("aria-disabled")).toBe("false");
  });

  it("lets a write retry an unreadable value", async () => {
    const onAutostart = vi.fn(async (enabled: boolean) => ({ enabled }));
    const view = await renderDialog({
      autostart: { available: true, enabled: null },
      onAutostart,
    });
    const startup = startupSwitch();

    await fireEvent.click(startup);

    await vi.waitFor(() => expect(onAutostart).toHaveBeenCalledWith(true));
    await view.rerender({ autostart: { available: true, enabled: true } });

    await vi.waitFor(() => expect(screen.getByText("On")).toBeTruthy());
    expect(screen.queryByText("Could not read the startup setting.")).toBeNull();
    expect(startup.checked).toBe(true);
  });

  it("keeps the error visible when the retry fails", async () => {
    const write = deferred<unknown>();
    const view = await renderDialog({
      autostart: { available: true, enabled: null },
      onAutostart: () => write.promise,
    });

    await fireEvent.click(startupSwitch());
    await vi.waitFor(() => expect(screen.getByText("Saving...")).toBeTruthy());

    write.reject(new Error("access denied"));
    await view.rerender({
      autostartError: "could not update the Windows startup entry",
    });

    await vi.waitFor(() =>
      expect(
        screen.getByText("could not update the Windows startup entry"),
      ).toBeTruthy(),
    );
    expect(screen.getByText("Unknown")).toBeTruthy();
    expect(startupSwitch().checked).toBe(false);
    expect(startupSwitch().getAttribute("aria-disabled")).toBe("false");
  });

  it("shows a failed status read instead of the portable note", async () => {
    await renderDialog({
      autostart: null,
      autostartReadFailed: true,
    });

    expect(screen.getByText("Could not read the startup setting.")).toBeTruthy();
    expect(screen.getByText("Unknown")).toBeTruthy();
    expect(screen.queryByText(/installed build only/i)).toBeNull();
  });

  it("shows only one alert when a settings error and a registry error exist", async () => {
    await renderDialog({
      error: "could not save settings",
      autostartError: "could not update the Windows startup entry",
    });

    const alerts = screen.getAllByRole("alert");
    expect(alerts).toHaveLength(1);
    expect(alerts[0].textContent).toContain("could not save settings");
  });

  it("applies an available autostart toggle through the parent callback", async () => {
    const onAutostart = vi.fn(async (enabled: boolean) => ({ enabled }));
    await renderDialog({
      autostart: { available: true, enabled: false },
      onAutostart,
    });

    expect(startupSwitch().getAttribute("aria-disabled")).toBe("false");
    expect(screen.queryByText(/installed build only/i)).toBeNull();

    await fireEvent.click(startupSwitch());

    await vi.waitFor(() => expect(onAutostart).toHaveBeenCalledWith(true));
  });

  it("shows one pending state during the write, then the live result", async () => {
    const write = deferred<unknown>();
    const onAutostart = vi.fn(() => write.promise);
    const view = await renderDialog({
      autostart: { available: true, enabled: false },
      onAutostart,
    });
    const startup = startupSwitch();

    await fireEvent.click(startup);

    await vi.waitFor(() => expect(onAutostart).toHaveBeenCalledWith(true));
    expect(screen.getByText("Saving...")).toBeTruthy();
    expect(screen.queryByText("On")).toBeNull();
    expect(screen.queryByText("Off")).toBeNull();
    expect(startup.checked).toBe(true);
    expect(startup.getAttribute("aria-disabled")).toBe("true");

    // A second click during the write is ignored and cannot drift the switch.
    await fireEvent.click(startup);
    expect(onAutostart).toHaveBeenCalledTimes(1);
    expect(startup.checked).toBe(true);

    write.resolve(undefined);
    await view.rerender({ autostart: { available: true, enabled: true } });

    await vi.waitFor(() => expect(screen.getByText("On")).toBeTruthy());
    expect(screen.queryByText("Saving...")).toBeNull();
    expect(startup.checked).toBe(true);
    expect(startup.getAttribute("aria-disabled")).toBe("false");
  });

  it("reverts the switch and clears the pending state when the write rejects", async () => {
    const write = deferred<unknown>();
    const onAutostart = vi.fn(() => write.promise);
    await renderDialog({
      autostart: { available: true, enabled: false },
      onAutostart,
    });
    const startup = startupSwitch();

    await fireEvent.click(startup);
    await vi.waitFor(() => expect(onAutostart).toHaveBeenCalledWith(true));
    expect(screen.getByText("Saving...")).toBeTruthy();
    expect(startup.checked).toBe(true);

    write.reject(new Error("access denied"));

    await vi.waitFor(() => expect(screen.getByText("Off")).toBeTruthy());
    expect(screen.queryByText("Saving...")).toBeNull();
    expect(startup.checked).toBe(false);
    expect(startup.getAttribute("aria-disabled")).toBe("false");
  });

  it("ignores a click in the portable build without writing", async () => {
    const onAutostart = vi.fn(async () => undefined);
    await renderDialog({ onAutostart });
    const startup = startupSwitch();

    await fireEvent.click(startup);

    expect(onAutostart).not.toHaveBeenCalled();
    expect(startup.checked).toBe(false);
    expect(startup.getAttribute("aria-disabled")).toBe("true");
  });

  it("keeps the dialog open while an autostart write is in flight", async () => {
    const write = deferred<unknown>();
    const onClose = vi.fn();
    await renderDialog({
      autostart: { available: true, enabled: false },
      onAutostart: () => write.promise,
      onClose,
    });

    await fireEvent.click(startupSwitch());
    const close = screen.getByRole("button", {
      name: "CLOSE",
    }) as HTMLButtonElement;
    await vi.waitFor(() => expect(close.disabled).toBe(true));

    const dialog = document.querySelector("dialog") as HTMLDialogElement;
    await fireEvent(dialog, new Event("cancel", { cancelable: true }));
    expect(onClose).not.toHaveBeenCalled();

    write.resolve(undefined);
    await vi.waitFor(() => expect(close.disabled).toBe(false));
    await fireEvent.click(close);
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("does nothing when SAVE is pressed during an autostart write", async () => {
    const write = deferred<unknown>();
    const onSave = vi.fn(async () => undefined);
    await renderDialog({
      autostart: { available: true, enabled: false },
      onAutostart: () => write.promise,
      onSave,
    });

    await fireEvent.click(startupSwitch());
    await vi.waitFor(() => expect(screen.getByText("Saving...")).toBeTruthy());

    const save = screen.getByRole("button", {
      name: "SAVE",
    }) as HTMLButtonElement;
    expect(save.disabled).toBe(true);
    await fireEvent.click(save);
    expect(onSave).not.toHaveBeenCalled();

    write.resolve(undefined);
    await vi.waitFor(() => expect(save.disabled).toBe(false));
  });

  it("shows an autostart error from the parent", async () => {
    await renderDialog({
      autostart: { available: true, enabled: false },
      autostartError: "could not update the Windows startup entry",
    });

    expect(
      screen.getByText("could not update the Windows startup entry"),
    ).toBeTruthy();
  });

  it("sends both changed fields to save_settings", async () => {
    await renderDialog();

    await fireEvent.click(dryRunSwitch());
    await fireEvent.input(retentionInput(), { target: { value: "45" } });
    await fireEvent.click(screen.getByRole("button", { name: "SAVE" }));

    await vi.waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("save_settings", {
        settings: settings({
          dry_run_default: true,
          log_retention_days: 45,
        }),
      }),
    );
  });

  it("clamps an out-of-range retention before saving", async () => {
    await renderDialog();
    const save = screen.getByRole("button", { name: "SAVE" });

    await fireEvent.input(retentionInput(), { target: { value: "0" } });
    await fireEvent.click(save);
    await vi.waitFor(() =>
      expect(invoke).toHaveBeenLastCalledWith("save_settings", {
        settings: settings({ log_retention_days: 1 }),
      }),
    );

    await fireEvent.input(retentionInput(), { target: { value: "400" } });
    await fireEvent.click(save);
    await vi.waitFor(() =>
      expect(invoke).toHaveBeenLastCalledWith("save_settings", {
        settings: settings({ log_retention_days: 365 }),
      }),
    );
  });

  it("shows the corrupt notice once per session without writing on open, and SAVE clears the flag", async () => {
    const view = await renderDialog({ settings: { corrupt_recovered: true } });
    expect(screen.getByText(/was invalid/i)).toBeTruthy();
    expect(invoke).not.toHaveBeenCalled();

    await view.rerender({ open: false });
    await vi.waitFor(() =>
      expect(document.querySelector("dialog")?.open).toBe(false),
    );

    // The flag is still on disk, so the repeat open is suppressed in memory.
    await view.rerender({ open: true });
    await vi.waitFor(() =>
      expect(document.querySelector("dialog")?.open).toBe(true),
    );
    expect(screen.queryByText(/was invalid/i)).toBeNull();
    expect(invoke).not.toHaveBeenCalled();

    await fireEvent.click(screen.getByRole("button", { name: "SAVE" }));
    await vi.waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("save_settings", {
        settings: settings({ corrupt_recovered: false }),
      }),
    );
  });

  it("disables SAVE while the write is in flight and ignores a second click", async () => {
    let finishSave = () => {};
    const onSave = vi.fn(
      () =>
        new Promise<void>((resolve) => {
          finishSave = resolve;
        }),
    );

    render(SettingsDialog, {
      props: {
        open: true,
        settings: settings(),
        autostart: { ...DEFAULT_AUTOSTART },
        autostartReadFailed: false,
        ready: true,
        onSave,
        onAutostart: async () => undefined,
        onClose: () => {},
        onClosed: () => {},
      },
    });
    await vi.waitFor(() =>
      expect(document.querySelector("dialog")?.open).toBe(true),
    );

    const save = screen.getByRole("button", {
      name: "SAVE",
    }) as HTMLButtonElement;
    await fireEvent.click(save);
    await vi.waitFor(() => expect(save.disabled).toBe(true));
    expect(save.getAttribute("aria-busy")).toBe("true");

    await fireEvent.click(save);
    expect(onSave).toHaveBeenCalledTimes(1);

    finishSave();
    await vi.waitFor(() => expect(save.disabled).toBe(false));
  });

  it("blocks saving when the settings file could not be read", async () => {
    const onSave = vi.fn(async () => undefined);
    await renderDialog({ blocked: true, onSave });

    const save = screen.getByRole("button", {
      name: "SAVE",
    }) as HTMLButtonElement;
    expect(save.disabled).toBe(true);
    expect(
      screen.getByText(/settings file could not be read/i),
    ).toBeTruthy();
    await fireEvent.click(save);
    expect(onSave).not.toHaveBeenCalled();
  });

  it("shows the permanent delete toggle on by default and saves it", async () => {
    await renderDialog();

    expect(permanentSwitch().checked).toBe(true);
    expect(
      screen.getByText(/regenerable caches.*deleted permanently/i),
    ).toBeTruthy();

    await fireEvent.click(permanentSwitch());
    await fireEvent.click(screen.getByRole("button", { name: "SAVE" }));

    await vi.waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("save_settings", {
        settings: settings({ permanent_delete_regenerable: false }),
      }),
    );
  });

  it("keeps the stored acknowledgement when another setting is saved", async () => {
    await renderDialog({ settings: { permanent_delete_ack: true } });

    await fireEvent.click(screen.getByRole("button", { name: "SAVE" }));

    await vi.waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("save_settings", {
        settings: settings({ permanent_delete_ack: true }),
      }),
    );
  });

  it("keeps the dialog open while a save is in flight", async () => {
    let finishSave = () => {};
    const onSave = vi.fn(
      () =>
        new Promise<void>((resolve) => {
          finishSave = resolve;
        }),
    );
    const onClose = vi.fn();

    render(SettingsDialog, {
      props: {
        open: true,
        settings: settings(),
        autostart: { ...DEFAULT_AUTOSTART },
        autostartReadFailed: false,
        ready: true,
        onSave,
        onAutostart: async () => undefined,
        onClose,
        onClosed: () => {},
      },
    });
    await vi.waitFor(() =>
      expect(document.querySelector("dialog")?.open).toBe(true),
    );

    const close = screen.getByRole("button", {
      name: "CLOSE",
    }) as HTMLButtonElement;
    await fireEvent.click(screen.getByRole("button", { name: "SAVE" }));
    await vi.waitFor(() => expect(close.disabled).toBe(true));

    const dialog = document.querySelector("dialog") as HTMLDialogElement;
    await fireEvent(dialog, new Event("cancel", { cancelable: true }));
    expect(onClose).not.toHaveBeenCalled();

    finishSave();
    await vi.waitFor(() => expect(close.disabled).toBe(false));
    await fireEvent.click(close);
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});
