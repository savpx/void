/** Display formatting for scan numbers. Decimal units, one decimal below 100. */

const BYTE_UNITS = ["B", "KB", "MB", "GB", "TB"] as const;
const COUNT_FORMAT = new Intl.NumberFormat("en-US");

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) {
    return "0 B";
  }

  let value = bytes;
  let unit = 0;
  while (value >= 999.5 && unit < BYTE_UNITS.length - 1) {
    value /= 1000;
    unit += 1;
  }

  if (unit === 0) {
    return `${Math.round(value)} B`;
  }

  const rounded = value >= 100 ? Math.round(value) : Math.round(value * 10) / 10;
  return `${rounded >= 100 ? rounded : rounded.toFixed(1)} ${BYTE_UNITS[unit]}`;
}

export function formatCount(value: number): string {
  return COUNT_FORMAT.format(Math.max(0, Math.round(value)));
}

/** One decimal below ten seconds, whole seconds above. */
export function formatDuration(ms: number): string {
  if (!Number.isFinite(ms) || ms <= 0) {
    return "0.0 s";
  }
  return ms < 10_000 ? `${(ms / 1000).toFixed(1)} s` : `${Math.round(ms / 1000)} s`;
}


