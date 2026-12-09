import { afterEach, describe, expect, it } from "vitest";
import { type Block, TextModel } from "../src/content/textModel";

function walk(html: string) {
  document.body.innerHTML = html;
  const model = new TextModel({ shadowRoot: () => null, isRendered: () => true, canOpenClosed: true });
  model.start(document.documentElement);
  model.work(() => true);
  const observer = new MutationObserver(() => {});
  observer.observe(document, { subtree: true, childList: true, attributes: true, attributeFilter: ["type", "value"] });
  const sync = () => {
    model.mutations(observer.takeRecords());
    model.work(() => true);
  };
  return { model, sync };
}

const fields = (model: TextModel) =>
  [...model.blocks]
    .filter((b) => b.kind === "field")
    .map((b) => ({ text: b.text, field: b.field, tag: b.el.localName }))
    .sort((a, b) => a.text.localeCompare(b.text));

afterEach(() => {
  document.body.innerHTML = "";
});

describe("fields", () => {
  it("makes text-like inputs, textareas and selects field blocks", () => {
    const { model } = walk(`
      <form>
        <label>Email <input type="email" value="a@example.test"></label>
        <input type="search" value="query">
        <input type="checkbox" value="on">
        <input type="hidden" value="csrf">
        <textarea>notes here</textarea>
        <select><option>One</option><option selected>Two</option></select>
      </form>`);
    expect(fields(model)).toEqual([
      { text: "a@example.test", field: true, tag: "input" },
      { text: "notes here", field: true, tag: "textarea" },
      { text: "query", field: true, tag: "input" },
      { text: "Two", field: true, tag: "select" },
    ]);
    expect([...model.blocks].some((b) => b.text.includes("One"))).toBe(false);
  });

  it("reads button inputs as labels, not fields", () => {
    const { model } = walk(`<input type="submit" value="Pay now">`);
    expect(fields(model)).toEqual([{ text: "Pay now", field: false, tag: "input" }]);
  });

  it("caps a field at 20000 units", () => {
    const { model } = walk("<textarea></textarea>");
    const area = document.querySelector("textarea") as HTMLTextAreaElement;
    area.value = "x".repeat(25_000);
    model.inputChanged(area);
    expect(fields(model)[0]?.text.length).toBe(20_000);
  });

  it("picks up typing and values set by script", () => {
    const { model } = walk(`<input value="old">`);
    const input = document.querySelector("input") as HTMLInputElement;
    const block = [...model.blocks][0] as Block;
    model.dirty.clear();

    input.value = "typed";
    model.inputChanged(input);
    expect(block.text).toBe("typed");
    expect(model.dirty.has(block)).toBe(true);

    model.dirty.clear();
    input.value = "from script";
    model.pollFields();
    expect(block.text).toBe("from script");
    expect(model.dirty.size).toBe(1);
  });
});

describe("passwords", () => {
  it("tracks password inputs without reading their value", () => {
    const { model } = walk(`<input type="password" value="hunter2">`);
    expect(model.passwords.size).toBe(1);
    expect(fields(model)).toEqual([]);
    expect([...model.blocks].some((b) => b.text.includes("hunter2"))).toBe(false);
  });

  it("keeps tracking a password input after it is switched to text (revealed)", () => {
    const { model, sync } = walk(`<input type="password" value="hunter2">`);
    const input = document.querySelector("input") as HTMLInputElement;
    input.type = "text";
    sync();
    expect([...model.passwords]).toEqual([input]);
    expect(fields(model)).toEqual([{ text: "hunter2", field: true, tag: "input" }]);

    input.type = "password";
    sync();
    expect([...model.passwords]).toEqual([input]);
    expect(fields(model)).toEqual([]);
  });

  it("never counts an input that was always text", () => {
    const { model, sync } = walk(`<input type="text" value="plain">`);
    (document.querySelector("input") as HTMLInputElement).type = "email";
    sync();
    expect(model.passwords.size).toBe(0);
  });

  it("forgets removed password inputs", () => {
    const { model, sync } = walk(`<div><input type="password"></div>`);
    document.querySelector("div")?.remove();
    sync();
    expect(model.passwords.size).toBe(0);
  });
});
