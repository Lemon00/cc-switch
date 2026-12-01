import { act, render } from "@testing-library/react";
import { EditorState } from "@codemirror/state";
import { EditorView, keymap } from "@codemirror/view";
import { describe, expect, it, vi } from "vitest";
import JsonEditor from "@/components/JsonEditor";
describe("JsonEditor", () => {
  it("preserves the view, selection, focus and undo across configuration changes", () => {
    const onChange = vi.fn();
    const { container, rerender, unmount } = render(
      <JsonEditor value="{}" onChange={onChange} />,
    );
    const view = EditorView.findFromDOM(
      container.querySelector(".cm-content") as HTMLElement,
    )!;
    act(() => {
      view.focus();
      view.dispatch({
        changes: { from: 1, insert: '"draft":1' },
        selection: { anchor: 3, head: 7 },
      });
    });
    const value = view.state.doc.toString();
    const selection = view.state.selection;
    onChange.mockClear();
    rerender(
      <JsonEditor
        value={value}
        onChange={onChange}
        darkMode
        language="javascript"
        showValidation={false}
        rows={8}
        height={140}
        ariaLabel="Script draft"
        placeholder="Enter script"
      />,
    );
    const content = container.querySelector(".cm-content") as HTMLElement;
    expect(EditorView.findFromDOM(content) === view).toBe(true);
    expect(content).toHaveAttribute("aria-label", "Script draft");
    expect(view.state.selection.eq(selection)).toBe(true);
    expect(view.hasFocus).toBe(true);
    expect(view.state.facet(EditorView.darkTheme)).toBe(true);
    expect(onChange).not.toHaveBeenCalled();
    const undo = view.state.facet(keymap).flat().find((key) => key.key === "Mod-z")?.run;
    expect(undo).toBeDefined();
    act(() => { expect(undo!(view)).toBe(true); });
    expect(view.state.doc.toString()).toBe("{}");
    expect(onChange).toHaveBeenLastCalledWith("{}");
    const destroy = vi.spyOn(view, "destroy");
    unmount();
    expect(destroy).toHaveBeenCalledOnce();
  });

  it("reconfigures read-only state without replacing the view or echoing external values", () => {
    const onChange = vi.fn();
    const { container, rerender } = render(
      <JsonEditor value="{}" onChange={onChange} />,
    );
    const view = EditorView.findFromDOM(
      container.querySelector(".cm-content") as HTMLElement,
    )!;
    rerender(<JsonEditor value={'{"external":true}'} onChange={onChange} readOnly />);
    expect(EditorView.findFromDOM(container.querySelector(".cm-content") as HTMLElement) === view).toBe(true);
    expect(view.state.facet(EditorState.readOnly)).toBe(true);
    expect(view.contentDOM).toHaveAttribute("contenteditable", "false");
    expect(view.state.doc.toString()).toBe('{"external":true}');
    expect(onChange).not.toHaveBeenCalled();
    rerender(<JsonEditor value={'{"external":true}'} onChange={onChange} />);
    expect(view.state.facet(EditorState.readOnly)).toBe(false);
    act(() => { view.dispatch({ changes: { from: 0, insert: " " } }); });
    expect(onChange).toHaveBeenLastCalledWith(' {"external":true}');
  });

  it("updates height and callbacks without recreating the editor view", () => {
    const firstOnChange = vi.fn();
    const secondOnChange = vi.fn();
    const { container, rerender } = render(
      <JsonEditor
        id="configuration-json"
        ariaLabel="Configuration JSON"
        value="{}"
        onChange={firstOnChange}
        height={60}
      />,
    );
    const content = container.querySelector(".cm-content");
    expect(content).not.toBeNull();
    const originalView = EditorView.findFromDOM(content as HTMLElement);
    expect(originalView).toBeDefined();
    expect(content).toHaveAttribute("aria-label", "Configuration JSON");
    rerender(
      <JsonEditor
        id="configuration-json"
        ariaLabel="Configuration JSON"
        value="{}"
        onChange={secondOnChange}
        height={120}
      />,
    );
    const currentContent = container.querySelector(".cm-content");
    const currentView = EditorView.findFromDOM(currentContent as HTMLElement);
    expect(currentView).toBe(originalView);
    expect(container.querySelector("#configuration-json")).toHaveStyle({
      height: "120px",
    });
    act(() => {
      currentView?.dispatch({
        changes: {
          from: 0,
          to: currentView.state.doc.length,
          insert: '{"changed":true}',
        },
      });
    });
    expect(firstOnChange).not.toHaveBeenCalled();
    expect(secondOnChange).toHaveBeenLastCalledWith('{"changed":true}');
  });
  it("keeps the cursor near the edited region when external normalization adds text", () => {
    const original = '{\n  "a": 1,\n  "b": 2\n}';
    const normalized = '{\n  "a": 1,\n  "added": true,\n  "b": 2\n}';
    const { container, rerender } = render(
      <JsonEditor value={original} onChange={vi.fn()} />,
    );
    const content = container.querySelector(".cm-content");
    const view = EditorView.findFromDOM(content as HTMLElement);
    const originalCursor = original.indexOf('"b"') + 1;
    act(() => {
      view?.dispatch({ selection: { anchor: originalCursor } });
    });
    rerender(<JsonEditor value={normalized} onChange={vi.fn()} />);
    expect(view?.state.selection.main.head).toBe(normalized.indexOf('"b"') + 1);
  });
  it("keeps the cursor on unchanged context between separate external edits", () => {
    const original = '{"a":1,"b":2,"c":3}';
    const normalized = '{"a":100,"b":2,"c":300}';
    const { container, rerender } = render(
      <JsonEditor value={original} onChange={vi.fn()} />,
    );
    const content = container.querySelector(".cm-content");
    const view = EditorView.findFromDOM(content as HTMLElement);
    const originalCursor = original.indexOf('"b"') + 1;
    act(() => {
      view?.dispatch({ selection: { anchor: originalCursor } });
    });
    rerender(<JsonEditor value={normalized} onChange={vi.fn()} />);
    expect(view?.state.selection.main.head).toBe(normalized.indexOf('"b"') + 1);
  });
});
