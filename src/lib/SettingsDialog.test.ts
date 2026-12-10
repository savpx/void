import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import SettingsDialog from "./SettingsDialog.svelte";
import { saveSettings } from "./settings";
import { DEFAULT_SETTINGS, type Settings } from "./types";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));

vi.mock("@tauri-apps/api/core", () => ({ invoke }));

function settings(overrides: Partial<Settings> = {}): Settings {
  return { ...DEFAULT_SETTINGS, ...overrides };
}

async function renderDialog(overrides: Partial<Settings> = {}) {
  const view = render(SettingsDialog, {
    props: {
      open: true,
      settings: settings(overrides),
      ready: true,
      onSave: saveSettings,
      onClose: () => {},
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

  it("renders the current settings without an autostart control", async () => {
    await renderDialog({ dry_run_default: true, log_retention_days: 90 });

    expect(dryRunSwitch().checked).toBe(true);
    expect(retentionInput().value).toBe("90");
    expect(screen.getByText("English")).toBeTruthy();
    expect(screen.queryByText(/autostart/i)).toBeNull();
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
    const view = await renderDialog({ corrupt_recovered: true });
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
        ready: true,
        onSave,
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
        ready: true,
        onSave,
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
