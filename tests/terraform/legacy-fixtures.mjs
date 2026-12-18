const meta = {
  name: "shop",
  region: "us-east-1",
  source: "compose",
  provider: "aws",
  budget: "balanced",
};

const network = {
  vpcCidr: "10.0.0.0/16",
  availabilityZones: 2,
  publicIngress: false,
  loadBalancer: "none",
  serviceDiscovery: false,
  securityGroupRules: [],
};

export const dbIR = {
  meta,
  compute: [
    {
      name: "api",
      source: "compose",
      kind: "web",
      image: "ghcr.io/acme/api:1.0.0",
      ports: [{ container: 8080, host: 8080, protocol: "tcp", public: true }],
      env: {},
      secrets: ["DATABASE_URL"],
      dependsOn: ["db", "cache"],
    },
  ],
  datastores: [
    { name: "db", engine: "postgres", version: "16", detected: true },
    { name: "cache", engine: "redis", detected: true },
  ],
  storage: [],
  network: {
    ...network,
    publicIngress: true,
    serviceDiscovery: true,
    securityGroupRules: [
      { from: "api", to: "db", port: 5432 },
      { from: "api", to: "cache", port: 6379 },
    ],
  },
};

export const awsEc2IR = {
  meta,
  compute: [
    {
      name: "web",
      source: "compose",
      kind: "web",
      image: "ghcr.io/acme/web:1.0.0",
      target: "ec2",
      ports: [{ container: 8080, host: 80, protocol: "tcp", public: true }],
      env: {},
      secrets: [],
      dependsOn: [],
    },
    {
      name: "worker",
      source: "compose",
      kind: "worker",
      image: "ghcr.io/acme/worker:1.0.0",
      target: "ec2",
      ports: [],
      env: {},
      secrets: [],
      dependsOn: [],
    },
  ],
  datastores: [],
  storage: [],
  network,
};

export const awsAppRunnerIR = {
  meta,
  compute: [
    {
      name: "web",
      source: "compose",
      kind: "web",
      image: "public.ecr.aws/acme/web:1.0.0",
      target: "apprunner",
      ports: [{ container: 8080, host: 8080, protocol: "tcp", public: true }],
      env: {},
      secrets: [],
      dependsOn: [],
    },
  ],
  datastores: [],
  storage: [],
  network,
};

export const awsMixedTargetIR = {
  meta,
  compute: [
    {
      name: "web",
      source: "compose",
      kind: "web",
      image: "public.ecr.aws/acme/web:1.0.0",
      target: "apprunner",
      ports: [{ container: 8080, host: 8080, protocol: "tcp", public: true }],
      env: {},
      secrets: [],
      dependsOn: [],
    },
    {
      name: "worker",
      source: "compose",
      kind: "worker",
      image: "ghcr.io/acme/worker:1.0.0",
      target: "fargate",
      ports: [],
      env: {},
      secrets: [],
      dependsOn: [],
    },
  ],
  datastores: [],
  storage: [],
  network,
};
