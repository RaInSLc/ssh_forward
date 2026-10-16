#!/usr/bin/env node
import { readFileSync } from "node:fs";

const schema = JSON.parse(readFileSync("schemas/config-v2.schema.json", "utf8"));
const example = JSON.parse(readFileSync("examples/config.json", "utf8"));
const problems = [];
const uuid = /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;

if (schema.properties?.version?.const !== example.version) {
  problems.push("schema version does not match examples/config.json");
}
if (schema.$defs?.host?.properties?.id?.format !== "uuid"
    || schema.$defs?.tunnel?.properties?.id?.format !== "uuid"
    || schema.$defs?.tunnel?.properties?.host_id?.format !== "uuid") {
  problems.push("schema IDs must use uuid format");
}
for (const host of example.hosts ?? []) {
  if (!uuid.test(host.id)) problems.push(`example host has invalid UUID: ${host.id}`);
}
for (const tunnel of example.tunnels ?? []) {
  if (!uuid.test(tunnel.id) || !uuid.test(tunnel.host_id)) {
    problems.push(`example tunnel has invalid UUID reference: ${tunnel.name}`);
  }
  if (tunnel.type === "dynamic" && tunnel.remote !== undefined) {
    problems.push(`dynamic example tunnel defines remote: ${tunnel.name}`);
  }
}
if (problems.length) {
  for (const problem of problems) console.error(`Schema check failed: ${problem}`);
  process.exit(1);
}
console.log("Schema baseline check passed.");
