/** Read Rust test selectors from the committed consumer's capability contracts. */
import { loadContracts } from "../validation/contracts.mjs";
import { validateContracts } from "../validation/affected.mjs";

const contracts = await loadContracts(process.cwd());
validateContracts(contracts);
const tests = new Map();
const requested = process.argv.slice(2);
if (!requested.length) {
  tests.set("mesh-talk-protocol/", ["mesh-talk-protocol", null]);
  requested.push("core-transport", "core-ratchet");
}
for (const id of requested) {
  const owner = contracts.find(contract => contract.id === id);
  if (!owner?.rust?.length) throw Error(`No Rust consumer selectors for ${id}`);
  for (const { package: pkg, filters } of owner.rust) {
    for (const filter of filters) tests.set(`${pkg}/${filter}`, [pkg, filter]);
  }
}
console.log(JSON.stringify([...tests.values()]));
