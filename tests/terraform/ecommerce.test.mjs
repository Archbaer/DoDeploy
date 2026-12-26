import { spawnSync } from "node:child_process";
import { mkdtempSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { rootCertificates } from "node:tls";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { verifyTerraform } from "../helpers/terraform.mjs";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const rustBin = process.env.DODEPLOY_RUST_BIN ?? join(root, "rust/target/release/dodeploy");
const selected = (process.env.DODEPLOY_TEST_PROVIDER ?? "").trim();
const providers = selected ? [selected] : ["aws", "gcp", "azure"];

const expected = {
  aws: {
    datastores: [
      'resource "aws_db_instance" "orders-db"',
      'resource "aws_db_instance" "catalog-db"',
      'resource "aws_elasticache_replication_group" "cart-cache"',
      'resource "aws_elasticache_replication_group" "queue-redis"',
    ],
    connections: [
      "aws_db_instance.orders-db.address",
      "aws_db_instance.catalog-db.address",
      "aws_elasticache_replication_group.cart-cache.primary_endpoint_address",
      "aws_elasticache_replication_group.queue-redis.primary_endpoint_address",
    ],
  },
  gcp: {
    datastores: [
      'resource "google_sql_database_instance" "orders-db"',
      'resource "google_sql_database_instance" "catalog-db"',
      'resource "google_redis_instance" "cart-cache"',
      'resource "google_redis_instance" "queue-redis"',
    ],
    connections: [
      "google_sql_database_instance.orders-db.private_ip_address",
      "google_sql_database_instance.catalog-db.private_ip_address",
      "google_redis_instance.cart-cache.host",
      "google_redis_instance.queue-redis.host",
    ],
  },
  azure: {
    datastores: [
      'resource "azurerm_postgresql_flexible_server" "orders-db"',
      'resource "azurerm_mysql_flexible_server" "catalog-db"',
      'resource "azurerm_redis_cache" "cart-cache"',
      'resource "azurerm_redis_cache" "queue-redis"',
    ],
    connections: [
      "azurerm_postgresql_flexible_server.orders-db.fqdn",
      "azurerm_mysql_flexible_server.catalog-db.fqdn",
      "azurerm_redis_cache.cart-cache.hostname",
      "azurerm_redis_cache.queue-redis.hostname",
    ],
  },
};

function workspace() {
  const dir = mkdtempSync(join(tmpdir(), "dodeploy-ecommerce-"));
  return { dir, out: join(dir, "out") };
}

function generate(input, provider, out, extra = []) {
  const result = spawnSync(
    rustBin,
    ["generate", input, "--provider", provider, "--no-interview", "--out", out, "--json", ...extra],
    { cwd: root, encoding: "utf8", timeout: 60_000, maxBuffer: 20 * 1024 * 1024 },
  );
  if (result.error) throw result.error;
  const output = `${result.stdout}\n${result.stderr}`;
  expect(output).not.toContain("SENTINEL_");
  return { status: result.status, payload: JSON.parse(result.stdout) };
}

function success(result) {
  expect(result.status, JSON.stringify(result.payload)).toBe(0);
  return result.payload;
}

function snapshot(dir) {
  return Object.fromEntries(
    readdirSync(dir)
      .sort()
      .map((name) => [name, readFileSync(join(dir, name), "utf8")]),
  );
}

function terraform(dir) {
  const files = snapshot(dir);
  expect(Object.values(files).join("\n")).not.toContain("SENTINEL_");
  return Object.entries(files)
    .filter(([name]) => name.endsWith(".tf"))
    .map(([, content]) => content)
    .join("\n");
}

function manifest(dir) {
  return JSON.parse(readFileSync(join(dir, ".dodeploy-manifest.json"), "utf8"));
}

function verify(dir, provider, variables = {}) {
  expect(verifyTerraform(dir, { provider, strict: true, variables })).toMatchObject({
    formatting: { passed: true },
    initialization: { passed: true },
    validation: { passed: true },
    mockPlan: { passed: true },
  });
}

describe("e-commerce generation and regeneration", () => {
  for (const provider of providers) {
    it(`${provider}: connects services, protects secrets, and preserves datastore credentials`, () => {
      const { dir, out } = workspace();
      const source = readFileSync(join(root, "tests/compose/fixtures/ecommerce.yaml"), "utf8");
      const input = join(dir, "compose.yaml");
      writeFileSync(input, source);
      const payload = success(generate(input, provider, out));
      const text = terraform(out);
      const config = text
        .split("\n")
        .filter((line) => !line.trimStart().startsWith("#"))
        .join("\n");

      for (const resource of expected[provider].datastores) expect(config).toContain(resource);
      const [orders, catalog, cart, queue] = expected[provider].connections;
      const urls = config
        .split("\n")
        .filter((line) => /"(?:postgres|mysql|rediss?):\/\//.test(line));
      expect(urls).toHaveLength(4);
      expect(
        urls.some(
          (line) =>
            line.includes("postgres://") && line.includes(orders) && line.includes(":5432/orders"),
        ),
      ).toBe(true);
      expect(
        urls.some(
          (line) =>
            line.includes("mysql://") && line.includes(catalog) && line.includes(":3306/catalog"),
        ),
      ).toBe(true);
      expect(urls.some((line) => line.includes(cart) && /\/1"/.test(line))).toBe(true);
      expect(urls.some((line) => line.includes(queue) && /\/2"/.test(line))).toBe(true);

      for (const path of ["/api", "/stock", "/events"]) {
        expect(config).toMatch(new RegExp(`https?://[^"\\n]*orders-api[^"\\n]*${path}"`));
      }
      expect(config).not.toMatch(/https?:\/\/(?:Orders_API|2catalog|payments-api):/);
      expect(config).toContain("payments.example.com");
      expect(config).toContain("15432");
      expect(config).not.toContain("localhost:5000");
      for (const digit of [1, 2, 4, 5]) {
        expect(config).toContain(`sha256:${String(digit).repeat(64)}`);
      }
      if (provider !== "gcp") expect(config).toContain(`sha256:${"3".repeat(64)}`);
      for (const secret of ["STRIPE_SECRET_KEY", "payments"]) expect(config).toContain(secret);

      expect(payload.status).toBe("deferred");
      const deferred = payload.deferred.join("\n");
      expect(deferred).toContain("payments-api");
      if (provider === "aws") {
        expect(deferred).toContain("payments.example.com");
        expect(deferred).toContain("15432");
      }
      if (provider === "gcp") expect(deferred).toContain("does not run continuously");
      const strict = generate(input, provider, join(dir, "strict"), ["--fail-on-deferred"]);
      expect(strict.status).not.toBe(0);

      const before = manifest(out);
      expect(before.provider).toBe(provider);
      const withAnalytics = source.replace(
        "\nservices:\n",
        "\nservices:\n  analytics:\n    image: postgres:16\n",
      );
      writeFileSync(input, withAnalytics);
      success(generate(input, provider, out));
      const after = manifest(out);
      for (const [key, mapping] of Object.entries(before.passwordVariables)) {
        expect(after.passwordVariables[key]).toEqual(mapping);
      }
      expect(Object.keys(after.passwordVariables)).toHaveLength(
        Object.keys(before.passwordVariables).length + 1,
      );
      terraform(out);

      const other = provider === "aws" ? "gcp" : "aws";
      const unchanged = snapshot(out);
      const switched = generate(input, other, out);
      expect(switched.status).not.toBe(0);
      expect(snapshot(out)).toEqual(unchanged);

      const variables =
        provider === "gcp"
          ? {
              "orders-api_image": `registry.example.test/orders:1.0@sha256:${"2".repeat(64)}`,
              "x-2catalog_image": `registry.example.test/catalog@sha256:${"3".repeat(64)}`,
            }
          : {};
      verify(out, provider, variables);
    });

    it(`${provider}: preserves database TLS options and synthesizes conventional connections`, () => {
      const { dir, out } = workspace();
      const input = join(dir, "compose.yaml");
      writeFileSync(
        input,
        `services:
  web:
    image: nginx:1.27
    ports: ["8080:3000"]
    environment:
      DATABASE_URL: postgres://orders:SENTINEL_A@primary-db:5432/orders?sslmode=verify-full&application_name=checkout
      ORDERS_ENDPOINT: http://\${ORDERS_SERVICE:-checkout}:4001
  orders:
    image: ghcr.io/example/orders:1
    expose: ["4001"]
    networks:
      backend:
        aliases: [checkout]
  ordersdb:
    image: postgres:16
    environment:
      POSTGRES_USER: orders
      POSTGRES_DB: orders
    networks:
      backend:
        aliases: [primary-db]
networks:
  backend: {}
`,
      );
      success(generate(input, provider, out));
      const text = terraform(out);
      expect(text).toContain("sslmode=verify-full&application_name=checkout");
      expect(text).not.toContain("ORDERS_SERVICE");
      expect(text).not.toContain("http://checkout");
      expect(text).toMatch(/https?:\/\/(?:[^"\n]*-)?orders(?:[.:-][^"\n]*)?"/);
      const variables =
        provider === "gcp" ? {} : { dodeploy_database_ca_certificate: rootCertificates[0] };
      verify(out, provider, variables);
    });

    it(`${provider}: delivers Compose secrets and environment files without exposing credentials`, () => {
      const { dir, out } = workspace();
      const input = join(dir, "compose.yaml");
      writeFileSync(
        join(dir, "payments.env"),
        "LOG_LEVEL=info\nSTRIPE_SECRET_KEY=SENTINEL_ENVFILE\n",
      );
      writeFileSync(join(dir, "stripe.txt"), "SENTINEL_FILE");
      writeFileSync(
        input,
        `services:
  payments:
    image: ghcr.io/example/payments:1
    ports: ["8080:3000"]
    secrets:
      - stripe
      - source: webhook
        target: custom_webhook
    env_file: ./payments.env
secrets:
  stripe:
    file: ./stripe.txt
  webhook:
    external: true
`,
      );
      const payload = success(generate(input, provider, out));
      const text = terraform(out);
      expect(text).toContain("LOG_LEVEL");
      expect(text).toContain("STRIPE_SECRET_KEY");
      expect(text.toLowerCase()).toContain("webhook");
      expect(payload.status).toBe("deferred");
      expect(payload.deferred.length).toBeGreaterThan(0);
      const preview = success(generate(input, provider, join(dir, "preview"), ["--preview"]));
      expect(JSON.stringify(preview)).not.toContain("SENTINEL_");
      verify(out, provider);
    });
  }
});
