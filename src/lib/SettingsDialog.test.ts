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
      onSave: saveSettings,
      onRecover: saveSettings,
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

  it("shows the corrupt notice once, persists the cleared flag on open, and not on reopen", async () => {
    const view = await renderDialog({ corrupt_recovered: true });
    expect(screen.getByText(/was corrupt/i)).toBeTruthy();

    await vi.waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("save_settings", {
        settings: settings({ corrupt_recovered: false }),
      }),
    );

    // The parent applies the persisted settings; the notice stays for this
    // session.
    await view.rerender({ settings: settings({ corrupt_recovered: false }) });
    expect(screen.getByText(/was corrupt/i)).toBeTruthy();

    await view.rerender({ open: false });
    await vi.waitFor(() =>
      expect(document.querySelector("dialog")?.open).toBe(false),
    );

    await view.rerender({ open: true });
    await vi.waitFor(() =>
      expect(document.querySelector("dialog")?.open).toBe(true),
    );
    expect(screen.queryByText(/was corrupt/i)).toBeNull();
  });
});
