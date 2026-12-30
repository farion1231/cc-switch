// Only search is in scope for user code. The reference belongs to a particular
// match and is captured before any result reaches the script.
((request, source) => {
  const { parse, stringify } = JSON;
  const define = Object.defineProperty;
  const invoke = (args) => {
    const json = request(stringify(args));
    if (json == null) throw new Error("read failed");
    return parse(json);
  };
  function search(text, options = {}) {
    if (!options || typeof options !== "object" || Array.isArray(options) ||
        Object.values(options).some(v => v == null || typeof v === "function" ||
          typeof v === "symbol" || (typeof v === "number" && !Number.isFinite(v)))) {
      return invoke(null);
    }
    const page = invoke({ search: [text, options] });
    for (const hit of page.hits) {
      for (const snippet of hit.snippets) {
        const id = snippet.queryRef;
        delete snippet.queryRef;
        define(snippet, "read", {
          value: (radius = 0, offset = null) => invoke({ read: [id, radius, offset] }),
        });
      }
    }
    return page;
  }
  return Function("search", '"use strict";\n' + source)(search);
})
