// On-demand account totals. No office credentials, message data or resource
// names are needed. Adaptive samples are estimates, not a billing statement.
import { pathToFileURL } from "node:url";

const day = 86_400_000;
const hour = 3_600_000;
const allowances = {
  workers: 100_000,
  estimatedObjectRequests: 100_000,
  rowsRead: 5_000_000,
  rowsWritten: 100_000,
  durationGBs: 13_000,
};

function windowQuery(prefix, start, end) {
  const iso = (time) => new Date(time).toISOString().replace(".000Z", "Z");
  const args = `filter:{datetime_geq:"${iso(start)}",datetime_lt:"${iso(end)}"},limit:1000`;
  return `
    ${prefix}Workers:workersInvocationsAdaptive(${args}) {
      dimensions { httpResponseStatus } sum { requests errors }
    }
    ${prefix}Objects:durableObjectsInvocationsAdaptiveGroups(${args}) {
      dimensions { type } sum { requests errors }
    }
    ${prefix}Storage:durableObjectsPeriodicGroups(${args}) {
      sum { duration rowsRead rowsWritten exceededCpuErrors exceededMemoryErrors fatalInternalErrors }
    }`;
}

function totals(account, prefix) {
  const get = (suffix) => {
    const rows = account[prefix + suffix];
    if (!Array.isArray(rows) || !rows.length || rows.length >= 1000)
      throw Error("Missing or truncated analytics");
    return rows;
  };
  const workers = get("Workers"),
    objects = get("Objects"),
    storage = get("Storage");
  const sum = (rows, field, match = () => true) =>
    rows.reduce((n, row) => {
      const value = row.sum?.[field];
      if (!Number.isFinite(value) || value < 0)
        throw Error("Incomplete analytics");
      return match(row.dimensions) ? n + value : n;
    }, 0);
  const raw = sum(objects, "requests");
  const frames = sum(
    objects,
    "requests",
    (dims) => dims.type === "hibernation",
  );
  return {
    workers: sum(workers, "requests"),
    estimatedObjectRequests: raw - frames + frames / 20,
    rowsRead: sum(storage, "rowsRead"),
    rowsWritten: sum(storage, "rowsWritten"),
    durationGBs: sum(storage, "duration"),
    objectEvents: raw,
    hibernationEvents: frames,
    workerErrors: sum(workers, "errors"),
    objectErrors: sum(objects, "errors"),
    limited: sum(
      workers,
      "requests",
      (dims) => dims.httpResponseStatus === 429,
    ),
    unavailable: sum(
      workers,
      "requests",
      (dims) => dims.httpResponseStatus === 503,
    ),
    runtimeLimits:
      sum(storage, "exceededCpuErrors") + sum(storage, "exceededMemoryErrors"),
    internalErrors: sum(storage, "fatalInternalErrors"),
  };
}

export async function report({
  account,
  token,
  now = Date.now(),
  request = fetch,
}) {
  if (!/^[a-f0-9]{32}$/.test(account ?? "") || !token?.trim())
    throw Error("Set CLOUDFLARE_ACCOUNT_ID and CLOUDFLARE_API_TOKEN");
  const end = Math.floor(now / 60_000) * 60_000;
  const start = end - (end % day);
  if (end === start) throw Error("No completed minute in the current UTC day");
  const recent = Math.max(start, end - hour);
  const query = `query($id:String!) { viewer { accounts(filter:{accountTag:$id}) {
    ${windowQuery("today", start, end)}
    ${recent === start ? "" : windowQuery("recent", recent, end)}
  } } }`;
  const response = await request(
    "https://api.cloudflare.com/client/v4/graphql",
    {
      method: "POST",
      redirect: "error",
      signal: AbortSignal.timeout(20000),
      headers: {
        authorization: "Bearer " + token,
        "content-type": "application/json",
      },
      body: JSON.stringify({ query, variables: { id: account } }),
    },
  );
  if (!response.ok) throw Error("Analytics request failed");
  const { data, errors } = await response.json();
  if (errors?.length || data?.viewer?.accounts?.length !== 1)
    throw Error("Analytics unavailable");
  const source = data.viewer.accounts[0];
  const current = totals(source, "today");
  const sample = recent === start ? current : totals(source, "recent");
  const budget = {};
  const warnings = [];
  for (const [metric, limit] of Object.entries(allowances)) {
    const used = current[metric];
    const projection =
      end - recent < 10 * 60_000
        ? null
        : used + (sample[metric] * (start + day - end)) / (end - recent);
    budget[metric] = { limit, used, projection };
    if (used >= limit * 0.8 || projection >= limit * 0.8) warnings.push(metric);
  }
  for (const key of [
    "limited",
    "unavailable",
    "runtimeLimits",
    "internalErrors",
  ])
    if (sample[key]) warnings.push(key);
  return {
    throughExclusive: new Date(end).toISOString(),
    reset: new Date(start + day).toISOString(),
    sampleMinutes: (end - recent) / 60_000,
    budget,
    recent: sample,
    warnings,
  };
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(process.argv[1]).href
) {
  try {
    const result = await report({
      account: process.env.CLOUDFLARE_ACCOUNT_ID,
      token: process.env.CLOUDFLARE_API_TOKEN,
    });
    console.log(JSON.stringify(result, null, 2));
    if (result.warnings.length) process.exitCode = 2;
  } catch {
    console.error(
      "Quota unknown. Check account ID, analytics access and completed UTC minutes.",
    );
    process.exitCode = 1;
  }
}
