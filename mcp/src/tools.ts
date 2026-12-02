import { Gateway } from "./gateway.js";

export type InferArgs = {
  name: string;
  samples: Record<string, unknown>[];
  description?: string;
};

export type ValidateArgs = {
  events: Record<string, unknown>[];
  contract_id?: string;
  yaml_content?: string;
  dry_run?: boolean;
  on_fail?: "quarantine" | "drop";
};

export type DeployArgs = {
  name: string;
  yaml_content: string;
  source?: string;
  deployed_by?: string;
};

export type QuarantineArgs = {
  contract_id?: string;
  limit?: number;
  offset?: number;
};

export function xorContractTarget(args: {
  contract_id?: string;
  yaml_content?: string;
}): void {
  const hasId = Boolean(args.contract_id);
  const hasYaml = Boolean(args.yaml_content);
  if (hasId === hasYaml) {
    throw new Error(
      "Pass exactly one of contract_id (deployed contract) or yaml_content (in-flight YAML via playground).",
    );
  }
}

export async function inferContract(gw: Gateway, args: InferArgs) {
  const inferred = (await gw.infer({
    name: args.name,
    samples: args.samples,
    description: args.description,
  })) as Record<string, unknown>;

  const suggested = await gw.searchSuggest({
    name: args.name,
    notes: args.description,
    samples: args.samples,
  });
  if (suggested && typeof suggested === "object" && suggested !== null) {
    const body = suggested as { nearest?: unknown[]; close_match?: boolean };
    const close = body.close_match !== false;
    const nearest = Array.isArray(body.nearest) ? body.nearest : [];
    if (close && nearest.length > 0) {
      inferred.similar_contracts = nearest.slice(0, 5).map((row) => {
        const r = row as Record<string, unknown>;
        return {
          contract_id: r.contract_id,
          name: r.name,
          similarity: r.similarity,
        };
      });
    }
  }
  return inferred;
}

export type FindSimilarContractsArgs = {
  contract_id?: string;
  samples?: Record<string, unknown>[];
  limit?: number;
};

export async function findSimilarContracts(gw: Gateway, args: FindSimilarContractsArgs) {
  const hasId = Boolean(args.contract_id);
  const hasSamples = Boolean(args.samples?.length);
  if (hasId === hasSamples) {
    throw new Error("Pass exactly one of contract_id or samples.");
  }
  if (args.contract_id) {
    const limit = args.limit ?? 10;
    const [related, duplicates] = await Promise.all([
      gw.searchRelated(args.contract_id, limit),
      gw.searchDuplicates(args.contract_id),
    ]);
    if (!related && !duplicates) {
      return { search_available: false };
    }
    return {
      search_available: true,
      contract_id: args.contract_id,
      ...(related ? { related } : {}),
      ...(duplicates ? { duplicates } : {}),
    };
  }
  const suggested = await gw.searchSuggest({
    samples: args.samples!,
    ...(args.limit != null ? {} : {}),
  });
  if (!suggested) {
    return { search_available: false };
  }
  const body = suggested as { nearest?: unknown[]; close_match?: boolean };
  const close = body.close_match !== false;
  const nearest = Array.isArray(body.nearest) ? body.nearest : [];
  return {
    search_available: true,
    close_match: close,
    ...(close && nearest.length > 0 ? { nearest } : { nearest: [] }),
    suggest: suggested,
  };
}

export async function validateEvents(gw: Gateway, args: ValidateArgs) {
  xorContractTarget(args);
  if (args.yaml_content) {
    const results = [];
    for (let i = 0; i < args.events.length; i++) {
      const body = await gw.playground(args.yaml_content, args.events[i]);
      results.push({ index: i, ...(typeof body === "object" && body ? body : { body }) });
    }
    return { mode: "playground", persisted: false, results };
  }
  return gw.ingest(args.contract_id!, args.events, {
    dryRun: args.dry_run !== false,
    onFail: args.on_fail,
  });
}

export function deployContract(gw: Gateway, args: DeployArgs) {
  return gw.deploy({
    name: args.name,
    yaml_content: args.yaml_content,
    source: args.source,
    deployed_by: args.deployed_by ?? "mcp",
  });
}

export function getQuarantine(gw: Gateway, args: QuarantineArgs) {
  return gw.quarantine({
    contractId: args.contract_id,
    limit: args.limit,
    offset: args.offset,
  });
}

export function listContracts(gw: Gateway) {
  return gw.listContracts();
}

export type EgressArgs = {
  contract_id: string;
  events: Record<string, unknown>[];
  disposition?: "block" | "fail" | "tag";
  dry_run?: boolean;
  on_fail?: "quarantine" | "drop";
  version?: string;
};

export type DropCountArgs = {
  contract_id: string;
  hours?: number;
};

export function egressValidate(gw: Gateway, args: EgressArgs) {
  return gw.egress(args.contract_id, args.events, {
    dryRun: args.dry_run !== false,
    disposition: args.disposition,
    onFail: args.on_fail,
    version: args.version,
  });
}

export function getDropCounts(gw: Gateway, args: DropCountArgs) {
  return gw.dropCounts(args.contract_id, args.hours);
}
