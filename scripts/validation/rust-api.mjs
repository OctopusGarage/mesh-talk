// Read compiler-resolved identities. Text matching on source cannot resolve pub use.
import assert from "node:assert/strict";

export function rustApiReview({ index, root, format_version: version }) {
  assert.ok(Number.isInteger(version) && index?.[root]?.inner?.module?.is_crate, "Expected rustdoc JSON");
  const crate = index[root];
  const findings = [];
  const signatures = new Map();
  const aliases = new Map();
  let functions = 0;
  for (const item of Object.values(index)) {
    if (item.crate_id !== crate.crate_id) continue;
    const { module, impl: implementation } = item.inner;
    if (!module && (!implementation || implementation.trait || implementation.blanket_impl)) continue;
    if (module?.is_stripped) continue;
    const scope = module ? ["module", item.id] : ["inherent", implementation.for, implementation.generics];
    const owner = module ? item.name : implementation.for.resolved_path?.path;
    for (const id of (module ?? implementation).items) {
      const member = index[id];
      assert.ok(member, "Missing rustdoc member");
      if (member.visibility !== "public") continue;
      const binding = member.inner.use;
      if (binding?.is_glob) continue;
      const name = binding?.name ?? member.name;
      if (!name) continue;
      const target = binding ? binding.id : member.id;
      if (target == null) continue;
      const key = JSON.stringify([scope, target]);
      const previous = aliases.get(key);
      if (previous && previous !== name)
        findings.push({ kind: "same-target", owner, names: [previous, name] });
      aliases.set(key, name);
      const fn = index[target]?.inner.function;
      if (!fn) continue;
      functions++;
      const stem = name.replace(/_(?:v[0-9]+|new|legacy|compat|optimized)$/u, "");
      const shape = { ...fn.sig, inputs: fn.sig.inputs.map(([, type]) => type) };
      const signature = JSON.stringify([scope, stem, shape, fn.generics, fn.header]);
      const other = signatures.get(signature);
      if (other && other.target !== target && other.name !== name)
        findings.push({ kind: "same-signature", owner, names: [other.name, name] });
      signatures.set(signature, { name, target });
    }
  }
  return { crate: crate.name, version, functions, findings };
}
