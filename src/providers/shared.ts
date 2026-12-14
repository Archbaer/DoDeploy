import type { ProjectIR } from "../ir/index.js";

const CONNECTION_URL_SCHEMES = [
  "postgresql://",
  "postgres://",
  "mysql://",
  "mariadb://",
  "maria://",
  "redis://",
  "mongodb+srv://",
  "mongodb://",
  "mongo://",
] as const;
const DB_SECRET_KEY = /(DATABASE_URL|DB_|POSTGRES|MYSQL|REDIS|MONGO)/i;

const connectionUrlStart = (
  lower: string,
): { index: number; scheme: (typeof CONNECTION_URL_SCHEMES)[number] } | undefined => {
  let best: { index: number; scheme: (typeof CONNECTION_URL_SCHEMES)[number] } | undefined;
  for (const scheme of CONNECTION_URL_SCHEMES) {
    const index = lower.indexOf(scheme);
    if (index !== -1 && (best === undefined || index < best.index)) best = { index, scheme };
  }
  return best;
};

/** Strip userinfo, query and fragment from a connection URL before reporting it. */
const redactConnectionUrl = (value: string): string | undefined => {
  const match = connectionUrlStart(value.toLowerCase());
  if (match === undefined) return undefined;
  const rest = value.slice(match.index);
  const endMatch = /[\s"'`<>]/.exec(rest);
  const end = endMatch === null ? rest.length : endMatch.index;
  const token = rest.slice(0, end);
  const prefix = value.slice(0, match.index);
  const suffix = rest.slice(end);
  const scheme = token.slice(0, match.scheme.length);
  const afterScheme = token.slice(match.scheme.length);
  const queryIndex = afterScheme.search(/[?#]/);
  const clean = queryIndex === -1 ? afterScheme : afterScheme.slice(0, queryIndex);
  const slashIndex = clean.indexOf("/");
  const authority = slashIndex === -1 ? clean : clean.slice(0, slashIndex);
  const path = slashIndex === -1 ? "" : clean.slice(slashIndex);
  const atIndex = authority.lastIndexOf("@");
  return atIndex === -1
    ? `${prefix}${scheme}${authority}${path}${suffix}`
    : `${prefix}${scheme}***@${authority.slice(atIndex + 1)}${path}${suffix}`;
};

/**
 * Shared gap-detection: finds references to a database in env/secret values
 * when no datastore service is declared in the IR. Connection URLs are
 * redacted so credentials never leak into recommendations.
 */
export function findDatabaseHints(ir: ProjectIR): string[] {
  return ir.compute.flatMap((c) => [
    ...c.secrets.filter((s) => DB_SECRET_KEY.test(s)),
    ...Object.values(c.env).flatMap((v) => {
      const redacted = redactConnectionUrl(v);
      return redacted === undefined ? [] : [redacted];
    }),
  ]);
}
