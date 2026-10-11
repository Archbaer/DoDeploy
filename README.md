# DoDeploy

**From Docker Compose to cloud infrastructure you can review and own.**

[![CI](https://github.com/Archbaer/DoDeploy/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/Archbaer/DoDeploy/actions/workflows/ci.yml)
[![npm version](https://img.shields.io/npm/v/@archbaer/dodeploy)](https://www.npmjs.com/package/@archbaer/dodeploy)
[![License](https://img.shields.io/github/license/Archbaer/DoDeploy)](LICENSE)

DoDeploy reads a `docker-compose.yaml`, recommends cloud services, and creates
editable Terraform for **AWS, GCP, or Azure**. No Compose file? Use the guided
interview to describe your app instead.

Analysis and generation run locally. DoDeploy does not call cloud APIs or provision
resources. It marks unfinished setup in the output so you can review it before deploy.

## See it in action

### Understand your Compose file

Get service recommendations with rationale and relative cost tiers.

![DoDeploy analyze command recommending AWS services for a Compose app](docs/images/cli-analyze.png)

### Describe an app interactively

Choose a provider and budget, then add services, ports, datastores, and storage needs.

![DoDeploy interactive interview collecting provider, budget, and service requirements](docs/images/cli-interview.svg)

### Generate Terraform to review

DoDeploy writes a six-file Terraform starter and reports anything left for you to configure.

![DoDeploy generate command writing Terraform files and reporting deferred setup](docs/images/cli-generate.svg)

## Quick start

Requires Node.js 22.12 or later.

```bash
npx @archbaer/dodeploy doctor docker-compose.yaml
npx @archbaer/dodeploy analyze docker-compose.yaml --provider aws
npx @archbaer/dodeploy generate docker-compose.yaml --provider aws
cd dodeploy-infra && terraform init && terraform plan
```

To start without a Compose file, run `npx @archbaer/dodeploy generate` and follow
the interview. To run without prompts, pass a Compose file and `--no-interview`.

## What it generates

`generate` writes `providers.tf`, `variables.tf`, `network.tf`, `compute.tf`,
`data.tf`, and `outputs.tf` to `dodeploy-infra/` by default. Current mappings include:

| Workload | AWS | GCP | Azure |
|---|---|---|---|
| Stateless containers | ECS Fargate + ALB | Cloud Run | Container Apps |
| Postgres / MySQL | RDS | Cloud SQL | Flexible Server |
| Redis | ElastiCache | Memorystore | Azure Cache for Redis |
| Object storage | S3 | GCS | Storage containers |

Review generated Terraform before applying. Stateful VM workloads, persistent
volume mounts, secret injection, and some network configuration still need manual
work. DoDeploy reports these as diagnostics or `TODO(dodeploy)` comments; a service
recommendation does not mean every runtime detail is implemented.

## How it works

1. Parse and validate Compose YAML.
2. Normalize services into a cloud-neutral model.
3. Apply provider rules and explain recommendations.
4. Render Terraform files, diagnostics, and deferred-work notes.

CI runs Terraform formatting, initialization, and validation checks for AWS, GCP,
and Azure. These checks validate generated configuration; they do not deploy it.

## Development

```bash
npm ci
npm run dev -- --help
npm run ci
npm run test:terraform
```

Built with Node.js, TypeScript, Commander, Clack, Zod, Terraform HCL renderers,
Vitest, and Biome.

## License

Apache-2.0
