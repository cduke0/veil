import { afterEach, describe, expect, it } from "vitest";
import { type Block, type ModelEnv, TextModel, rebaseHits } from "../src/content/textModel";

const OBSERVE: MutationObserverInit = {
  childList: true,
  characterData: true,
  subtree: true,
  attributes: true,
  attributeFilter: ["type", "value", "class", "style", "hidden", "open"],
};

function setup(html: string, env: Partial<ModelEnv> = {}) {
  document.body.innerHTML = html;
  const model = new TextModel({
    shadowRoot: (el) => el.shadowRoot,
    isRendered: (el) => !el.hasAttribute("hidden"),
    canOpenClosed: true,
    ...env,
  });
  model.start(document.documentElement);
  expect(model.work(() => true)).toBe(true);
  const observer = new MutationObserver(() => {});
  observer.observe(document, OBSERVE);
  /** Hand the model what changed since the last call and let it catch up. */
  const sync = () => {
    model.mutations(observer.takeRecords());
    model.work(() => true);
  };
  return { model, sync, stop: () => observer.disconnect() };
}

function textBlocks(model: TextModel): Block[] {
  return [...model.blocks].filter((b) => b.kind === "text");
}

function texts(model: TextModel): string[] {
  return textBlocks(model)
    .map((b) => b.text)
    .sort();
}

function blockWith(model: TextModel, text: string): Block {
  const b = [...model.blocks].find((x) => x.text === text);
  if (!b) throw new Error(`no block "${text}"`);
  return b;
}

afterEach(() => {
  document.body.innerHTML = "";
});

describe("block collection", () => {
  it("joins inline text under the nearest block element", () => {
    const { model } = setup("<p>Hello <b>wor</b><i>ld</i>, <a href='#'>you</a></p>");
    expect(texts(model)).toEqual(["Hello world, you"]);
    const b = blockWith(model, "Hello world, you");
    expect(b.nodes.map((n) => n.data)).toEqual(["Hello ", "wor", "ld", ", ", "you"]);
    expect(b.starts).toEqual([0, 6, 9, 11, 13]);
    expect(b.el.localName).toBe("p");
  });

  it("splits a block's text around nested blocks", () => {
    const { model } = setup("<div>intro<p>para</p>tail<ul><li>one</li><li>two</li></ul></div>");
    expect(texts(model)).toEqual(["intro", "one", "para", "tail", "two"]);
    expect(blockWith(model, "intro").el).toBe(blockWith(model, "tail").el);
  });

  it("turns <br> into a line break inside one block", () => {
    const { model } = setup("<p>12 Main St<br>Springfield<br><br>USA</p>");
    const b = blockWith(model, "12 Main St\nSpringfield\n\nUSA");
    expect(b.starts).toEqual([0, 11, 24]);
    expect(b.breaks).toEqual([0, 1, 2]);
  });

  it("skips script, style, noscript and template contents and whitespace-only runs", () => {
    const { model } = setup(
      "<p>shown</p><script>var secret = 1</script><style>p{}</style><noscript>ns</noscript><template><p>tpl</p></template>\n   \n",
    );
    expect(texts(model)).toEqual(["shown"]);
  });

  it("skips elements that aren't rendered and picks them up once shown", () => {
    const { model, sync } = setup("<p>shown</p><div hidden><p>later</p></div>");
    expect(texts(model)).toEqual(["shown"]);
    document.querySelector("div")?.removeAttribute("hidden");
    sync();
    expect(model.recheckHidden(() => true)).toBe(true);
    model.work(() => true);
    expect(texts(model)).toEqual(["later", "shown"]);
  });

  it("walks open and closed shadow roots", () => {
    const closed = new Map<Element, ShadowRoot>();
    const open = document.createElement("x-open");
    open.attachShadow({ mode: "open" }).innerHTML = "<p>open inside</p>";
    const shut = document.createElement("x-shut");
    const root = shut.attachShadow({ mode: "closed" });
    root.innerHTML = "<span>closed inside</span>";
    closed.set(shut, root);
    document.body.innerHTML = "";
    const model = new TextModel({
      shadowRoot: (el) => el.shadowRoot ?? closed.get(el) ?? null,
      isRendered: () => true,
      canOpenClosed: true,
    });
    const p = document.createElement("p");
    p.append("before ", shut, " after");
    document.body.append(open, p);
    model.start(document.documentElement);
    model.work(() => true);
    expect(texts(model)).toEqual(["before closed inside after", "open inside"]);
    expect(model.shadowRoots.size).toBe(2);
    expect(model.unopenable).toBe(false);
  });

  it("flags a custom element whose closed shadow root can't be opened", () => {
    const shut = document.createElement("x-shut");
    shut.attachShadow({ mode: "closed" }).innerHTML = "<p>hidden from us</p>";
    document.body.innerHTML = "";
    document.body.append(shut);
    const model = new TextModel({ shadowRoot: (el) => el.shadowRoot, isRendered: () => true, canOpenClosed: false });
    model.start(document.documentElement);
    model.work(() => true);
    expect(texts(model)).toEqual([]);
    expect(model.unopenable).toBe(true);
  });

  it("can be sliced and still finds everything", () => {
    const html = Array.from({ length: 50 }, (_, i) => `<div><p>para ${i}</p><p>more ${i}</p></div>`).join("");
    document.body.innerHTML = html;
    const model = new TextModel({ shadowRoot: () => null, isRendered: () => true, canOpenClosed: true });
    model.start(document.documentElement);
    let steps = 0;
    let rounds = 0;
    while (!model.work(() => steps++ % 3 !== 2)) rounds++;
    expect(rounds).toBeGreaterThan(10);
    expect(textBlocks(model)).toHaveLength(100);
  });
});

describe("keeping up with changes", () => {
  it("keeps block ids and only marks changed blocks dirty", () => {
    const { model, sync } = setup("<p>first</p><p>second <b>bold</b></p><p>third</p>");
    const ids = new Map(textBlocks(model).map((b) => [b.text, b.id]));
    model.dirty.clear();
    model.changedText.clear();

    const bold = document.querySelector("b")?.firstChild as Text;
    bold.data = "BOLD";
    sync();
    expect([...model.dirty].map((b) => b.text)).toEqual(["second BOLD"]);
    expect([...model.changedText].map((b) => b.text)).toEqual(["second BOLD"]);
    expect(blockWith(model, "second BOLD").id).toBe(ids.get("second bold"));
    expect(blockWith(model, "first").id).toBe(ids.get("first"));
  });

  it("re-reads a block when children are added and drops removed ones", () => {
    const { model, sync } = setup("<div id=box><p>keep</p><p id=gone>gone</p></div>");
    model.dirty.clear();
    const box = document.getElementById("box") as HTMLElement;
    box.insertAdjacentHTML("beforeend", "<section><p>new <em>one</em></p></section>");
    document.getElementById("gone")?.remove();
    sync();
    expect(texts(model)).toEqual(["keep", "new one"]);
    expect([...model.dirty].map((b) => b.text)).toEqual(["new one"]);
  });

  it("follows a replaced body", () => {
    const { model, sync } = setup("<p>old</p>");
    const body = document.createElement("body");
    body.innerHTML = "<p>new body</p>";
    document.documentElement.replaceChild(body, document.body);
    sync();
    expect(texts(model)).toEqual(["new body"]);
  });

  it("keeps old hits over the edit until the new text is scanned", () => {
    const { model, sync } = setup("<p>call 555-0100 now</p>");
    const b = blockWith(model, "call 555-0100 now");
    model.setHits(b, b.text, [{ start: 5, end: 13, category: "phone", confidence: 0.9 }]);
    (document.querySelector("p")?.firstChild as Text).data = "call 555-0199 now";
    sync();
    expect(b.hits).toEqual([{ start: 5, end: 13, category: "phone", confidence: 0.9 }]);
    expect(model.dirty.has(b)).toBe(true);
  });
});

describe("rebaseHits", () => {
  const hit = (start: number, end: number) => ({ start, end, category: "email", confidence: 1 });

  it("keeps hits before the edit and shifts those after it", () => {
    expect(rebaseHits("ab XX cd", "ab XXXX cd", [hit(0, 2), hit(6, 8)])).toEqual([hit(0, 2), hit(8, 10)]);
  });

  it("stretches a hit that touches the edit over all of it", () => {
    expect(rebaseHits("id: 1234 ok", "id: 12345678 ok", [hit(4, 8)])).toEqual([hit(4, 12)]);
    expect(rebaseHits("id: 1234 ok", "id: 1 ok", [hit(4, 8)])).toEqual([hit(4, 5)]);
  });

  it("drops a hit whose text was deleted", () => {
    expect(rebaseHits("abcXYZdef", "abcdef", [hit(3, 6)])).toEqual([]);
  });
});
