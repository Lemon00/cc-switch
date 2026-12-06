import { describe, expect, it } from "vitest";
import {
  adaptSvgToTheme,
  getIcon,
  isDarkInk,
  needsLightBacking,
} from "@/icons/extracted";
describe("isDarkInk", () => {
  it("treats only near-black as dark, not saturated dark colors", () => {
    expect(isDarkInk("#000000")).toBe(true);
    expect(isDarkInk("#111")).toBe(true);
    expect(isDarkInk("#3A3B45")).toBe(true);
    expect(isDarkInk("#C7000B")).toBe(false);
    expect(isDarkInk("#FF0000")).toBe(false);
    expect(isDarkInk("#FFD21E")).toBe(false);
  });
});
describe("adaptSvgToTheme", () => {
  it("keeps near-black details on multi-color icons", () => {
    const opencode = getIcon("opencode");
    expect(adaptSvgToTheme(opencode)).toBe(opencode);
    const multiColor = '<svg><path fill="#FFD21E"/><path fill="#111111"/></svg>';
    expect(adaptSvgToTheme(multiColor)).toBe(multiColor);
  });
  it("recolors single-ink near-black icons", () => {
    const svg = '<svg><path fill="#000000"/><path stroke="#111"/></svg>';
    expect(adaptSvgToTheme(svg)).toBe(
      '<svg><path fill="currentColor"/><path stroke="currentColor"/></svg>',
    );
  });
  it("leaves saturated reds alone", () => {
    const redSvg = '<svg><path fill="#C7000B"/></svg>';
    expect(adaptSvgToTheme(redSvg)).toContain("#C7000B");
  });
  it("ignores paints inside masks and clip paths", () => {
    const svg =
      '<svg><defs><clipPath id="a"><rect fill="white"/></clipPath></defs><path fill="#000000" d="M0 0"/></svg>';
    const out = adaptSvgToTheme(svg);
    expect(out).toBe(svg.replace('fill="#000000"', 'fill="currentColor"'));
  });
  it("leaves icons that also paint near-white untouched", () => {
    const svg = '<svg><path fill="#111111"/><path fill="#ffffff"/></svg>';
    expect(adaptSvgToTheme(svg)).toBe(svg);
  });
});
describe("needsLightBacking", () => {
  it("is false for tile and themable icons, true for raster icons", () => {
    expect(needsLightBacking("commandcode")).toBe(false);
    expect(needsLightBacking("openai")).toBe(false);
    expect(needsLightBacking("anthropic")).toBe(false);
    expect(needsLightBacking("huoshan")).toBe(true);
  });
  it("backs multi-color SVGs that keep near-black ink after adaptation", () => {
    // 近黑部分不改色、直接画在透明底上的多色图标，深色卡片上要垫浅色底
    expect(needsLightBacking("opencode")).toBe(true);
  });
});
