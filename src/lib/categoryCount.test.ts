import { describe, expect, it } from "vitest";
import registrySource from "../../src-tauri/src/scanner/category.rs?raw";
import { DEFAULT_CATEGORY_COUNT } from "./types";

/** Returns the `CATEGORIES` array literal from the Rust registry source. */
function categoriesLiteral(source: string): string {
  const declaration = "pub const CATEGORIES";
  const start = source.indexOf(declaration);
  if (start === -1) {
    throw new Error(`could not find \`${declaration}\` in category.rs`);
  }
  const marker = "= [";
  const open = source.indexOf(marker, start);
  if (open === -1) {
    throw new Error(`could not find \`${marker}\` after \`${declaration}\``);
  }
  const close = source.indexOf("];", open);
  if (close === -1) {
    throw new Error(
      `could not find the end of the array after \`${declaration}\``,
    );
  }
  return source.slice(open + marker.length, close);
}

describe("category registry", () => {
  it("has the same number of categories as DEFAULT_CATEGORY_COUNT", () => {
    const literal = categoriesLiteral(registrySource);
    const ids = literal.match(/\bid:\s*"/g) ?? [];

    expect(
      ids.length,
      `src-tauri/src/scanner/category.rs defines ${ids.length} categories but ` +
        `DEFAULT_CATEGORY_COUNT in src/lib/types.ts is ${DEFAULT_CATEGORY_COUNT}`,
    ).toBe(DEFAULT_CATEGORY_COUNT);
  });
});
