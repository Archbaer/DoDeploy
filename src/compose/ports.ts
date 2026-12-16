import type { Diagnostic, Port } from "../ir/schema.js";
import type { ComposePort, ComposeService } from "./schema.js";

export type DiagnosticLike = Pick<Diagnostic, "stage" | "severity" | "message">;

export function memoryToMb(raw: string): number | undefined {
  const match = /^(\d+(?:\.\d+)?)(K|M|G)B?$/i.exec(raw.trim());
  if (!match) return undefined;
  const value = Number(match[1]);
  const unit = match[2]?.toUpperCase();
  if (unit === "G") return Math.round(value * 1024);
  if (unit === "M") return Math.round(value);
  return Math.max(1, Math.round(value / 1024));
}

const DURATION_UNITS: Record<string, number> = {
  us: 1 / 1_000_000,
  ms: 1 / 1000,
  s: 1,
  m: 60,
  h: 3600,
};

export function durationToSeconds(raw: string): number | undefined {
  // Composite durations ("1m30s") are consumed strictly left to right — any
  // leading/trailing junk ("bad30s", "-10s") rejects the whole string instead
  // of silently parsing a suffix.
  let rest = raw.trim();
  if (rest === "" || rest.startsWith("-")) return undefined;
  let total = 0;
  while (rest.length > 0) {
    const match = /^(\d+(?:\.\d+)?)(us|ms|s|m|h)/.exec(rest);
    if (!match) return undefined;
    total += Number(match[1]) * (DURATION_UNITS[match[2] as string] ?? 0);
    rest = rest.slice(match[0].length);
  }
  // Provider bounds: healthcheck intervals/timeouts must be positive, so a
  // positive sub-second duration clamps up to 1s rather than flooring to 0.
  return Math.max(1, Math.round(total));
}

const isUnspecifiedIpv6 = (raw: string): boolean => {
  if (!raw.includes(":")) return false;
  const doubleColon = raw.indexOf("::");
  if (doubleColon !== -1 && raw.indexOf("::", doubleColon + 2) !== -1) return false;
  const groups = raw.split("::").flatMap((part) => (part === "" ? [] : part.split(":")));
  if (groups.some((group) => !/^0{1,4}$/i.test(group))) return false;
  return doubleColon === -1 ? groups.length === 8 : groups.length < 8;
};

/** Host IPs that mean "all interfaces" — anything else explicit is a restricted binding. */
const isWildcardHostIp = (ip: string): boolean => {
  const trimmed = ip.trim();
  if (trimmed === "0.0.0.0") return true;
  const inner = trimmed.startsWith("[") && trimmed.endsWith("]") ? trimmed.slice(1, -1) : trimmed;
  return isUnspecifiedIpv6(inner);
};

export function toPort(
  spec: ComposePort,
  serviceName: string,
  diagnostics: DiagnosticLike[],
): Port | undefined {
  const normalizeHostIp = (raw: string | undefined): string | undefined => {
    if (raw === undefined) return undefined;
    const trimmed = raw.trim();
    return trimmed.toLowerCase() === "localhost" ? "localhost" : trimmed;
  };
  const restrict = (hostIp: string): void => {
    diagnostics.push({
      stage: "normalize",
      severity: "warning",
      message: `service "${serviceName}": port bound to host IP "${hostIp}" is not publicly reachable; generated config keeps it internal`,
    });
  };

  if (typeof spec === "object" && "target" in spec) {
    const published = spec.published === undefined ? undefined : Number(spec.published);
    const validHost = published !== undefined && Number.isInteger(published);
    const hostIp = normalizeHostIp(spec.host_ip);
    const restricted = hostIp !== undefined && !isWildcardHostIp(hostIp);
    if (restricted && validHost) restrict(hostIp);
    return {
      container: spec.target,
      ...(validHost ? { host: published } : {}),
      protocol: spec.protocol === "udp" ? "udp" : "tcp",
      public: restricted ? false : validHost,
    };
  }

  let raw = String(spec).trim();
  if (raw.includes("-")) {
    diagnostics.push({
      stage: "normalize",
      severity: "warning",
      message: `service "${serviceName}": port range "${raw}" is not supported and was skipped`,
    });
    return undefined;
  }

  // Optional leading host IP: IPv4, [bracketed IPv6] or localhost (Compose short syntax).
  const ipMatch = /^(\[[^\]]+\]|\d{1,3}(?:\.\d{1,3}){3}|localhost):/i.exec(raw);
  const hostIp = normalizeHostIp(ipMatch?.[1]);
  if (ipMatch) raw = raw.slice(ipMatch[0].length);
  const restricted = hostIp !== undefined && !isWildcardHostIp(hostIp);

  const parts = raw.split(":").filter((p) => p !== "");
  const last = parts.at(-1) ?? "";
  const [containerRaw, protoRaw] = last.split("/");
  const container = Number(containerRaw);

  if (!Number.isInteger(container)) {
    diagnostics.push({
      stage: "normalize",
      severity: "warning",
      message: `service "${serviceName}": cannot parse port "${raw}" and skipped it`,
    });
    return undefined;
  }

  const hostRaw = parts.length > 1 ? parts.at(-2) : undefined;
  const host = hostRaw !== undefined ? Number(hostRaw) : undefined;
  const validHost = host !== undefined && Number.isInteger(host);
  if (restricted && validHost) restrict(hostIp as string);
  return {
    container,
    ...(validHost ? { host } : {}),
    protocol: protoRaw === "udp" ? "udp" : "tcp",
    public: restricted ? false : validHost,
  };
}

export function serviceEnv(service: ComposeService): Record<string, string> {
  const env = service.environment;
  if (env === undefined || env === null) return {};
  if (!Array.isArray(env)) {
    return Object.fromEntries(Object.entries(env).map(([key, value]) => [key, value ?? ""]));
  }
  return Object.fromEntries(
    env.map((entry) => {
      const index = entry.indexOf("=");
      return index === -1 ? [entry, ""] : [entry.slice(0, index), entry.slice(index + 1)];
    }),
  );
}

export function datastoreEngine(image: string): { engine: string; version?: string } | undefined {
  // Strip any digest pin first: version comes only from the actual tag.
  const withoutDigest = image.split("@", 1)[0] ?? image;
  const name = withoutDigest.split("/").at(-1) ?? withoutDigest;
  const [base, tag] = name.split(":");
  const engines: Record<string, string> = {
    postgres: "postgres",
    mysql: "mysql",
    mariadb: "mysql",
    redis: "redis",
    mongo: "mongodb",
    mongodb: "mongodb",
  };
  const engine = engines[base?.toLowerCase() ?? ""];
  if (!engine) return undefined;
  return { engine, ...(tag !== undefined ? { version: tag } : {}) };
}

export function namedVolumeRefs(service: ComposeService): string[] {
  const refs: string[] = [];
  for (const volume of service.volumes) {
    if (typeof volume === "string") {
      const source = volume.split(":")[0];
      if (source) refs.push(source);
    } else if (volume.type === "volume" && volume.source) {
      refs.push(volume.source);
    }
  }
  return refs;
}
