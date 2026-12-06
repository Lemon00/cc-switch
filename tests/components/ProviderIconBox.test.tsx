import { render } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { ProviderIconBox } from "@/components/ProviderIconBox";
import { hasIcon, isTileIcon } from "@/icons/extracted";
import { iconMetadata } from "@/icons/extracted/metadata";
describe("ProviderIconBox", () => {
  it("lets icons with their own solid background fill the box", () => {
    const { container } = render(
      <ProviderIconBox icon="commandcode" name="Command Code" />,
    );
    const box = container.firstElementChild as HTMLElement;
    const glyph = box.firstElementChild as HTMLElement;
    expect(box.className).not.toContain("border-border");
    expect(glyph.style.width).toBe("32px");
    expect(glyph.className).toContain("object-cover");
  });
  it("keeps transparent logos small and centered inside a bordered box", () => {
    const { container } = render(
      <ProviderIconBox icon="huoshan" name="Volcengine" />,
    );
    const box = container.firstElementChild as HTMLElement;
    const img = box.querySelector("img") as HTMLImageElement;
    expect(box.className).toContain("border-border");
    expect(img.style.width).toBe("22px");
    expect(img.className).toContain("object-contain");
  });
  it("only marks icons that exist in the icon index", () => {
    const tiles = Object.keys(iconMetadata).filter(isTileIcon);
    expect(tiles.length).toBeGreaterThan(0);
    for (const name of tiles) {
      expect(hasIcon(name), name).toBe(true);
    }
  });
});
