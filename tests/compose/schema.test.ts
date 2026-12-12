import { describe, expect, it } from "vitest";
import { composeFileSchema } from "../../src/compose/index.js";

describe("composeFileSchema", () => {
  it("parses short-syntax ports and object environment", () => {
    const result = composeFileSchema.parse({
      services: {
        web: {
          image: "nginx:1.25",
          ports: ["80:3000", 8080],
          environment: { NODE_ENV: "production", OPTIONAL: null },
        },
      },
    });
    const web = result.services.web;
    expect(web?.ports).toEqual(["80:3000", 8080]);
    expect(web?.environment).toEqual({ NODE_ENV: "production", OPTIONAL: "" });
  });

  it("parses long-syntax ports", () => {
    const result = composeFileSchema.parse({
      services: {
        web: {
          image: "nginx",
          ports: [{ target: 3000, published: "80", protocol: "udp" }],
        },
      },
    });
    expect(result.services.web?.ports[0]).toEqual({
      target: 3000,
      published: "80",
      protocol: "udp",
    });
  });

  it("normalizes list-form environment to a map", () => {
    const result = composeFileSchema.parse({
      services: {
        web: { image: "nginx", environment: ["A=1", "B=two=2"] },
      },
    });
    expect(result.services.web?.environment).toEqual({ A: "1", B: "two=2" });
  });

  it("accepts long-form depends_on and extracts condition form keys", () => {
    const result = composeFileSchema.parse({
      services: {
        api: { image: "api", depends_on: { db: { condition: "service_healthy" } } },
      },
    });
    expect(result.services.api?.dependsOn).toEqual(["db"]);
  });

  it("accepts build args list and boolean mapping forms", () => {
    const result = composeFileSchema.parse({
      services: {
        listForm: { build: { args: ["FOO=bar", "BAZ"] } },
        mapForm: { build: { args: { FOO: "bar", DEBUG: true, COUNT: 2, UNSET: null } } },
      },
    });
    expect(result.services.listForm?.build).toEqual({ args: ["FOO=bar", "BAZ"] });
    expect(result.services.mapForm?.build).toEqual({
      args: { FOO: "bar", DEBUG: true, COUNT: 2, UNSET: null },
    });
  });

  it("rejects non-finite numbers and unsafe integers in numeric fields", () => {
    for (const service of [
      { image: "nginx", environment: { A: Infinity } },
      { image: "nginx", environment: { A: -Infinity } },
      { image: "nginx", ports: [{ target: Infinity }] },
      { image: "nginx", ports: [{ target: 80, published: Infinity }] },
      { image: "nginx", healthcheck: { retries: Infinity } },
      { image: "nginx", healthcheck: { retries: 9007199254740992 } },
      { image: "nginx", deploy: { resources: { limits: { cpus: Infinity } } } },
      { build: { args: { A: Infinity } } },
      { build: { args: { A: NaN } } },
    ]) {
      expect(composeFileSchema.safeParse({ services: { web: service } }).success).toBe(false);
    }
  });

  it("rejects a service with neither image nor build", () => {
    const result = composeFileSchema.safeParse({ services: { web: {} } });
    expect(result.success).toBe(false);
  });

  it("rejects an empty services record", () => {
    const result = composeFileSchema.safeParse({ services: {} });
    expect(result.success).toBe(false);
  });

  it("rejects a non-object document", () => {
    expect(composeFileSchema.safeParse(["not", "a", "mapping"]).success).toBe(false);
  });
});
