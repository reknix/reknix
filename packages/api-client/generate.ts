import openapiTS, { astToString } from "openapi-typescript";
import { readFileSync, writeFileSync } from "fs";

const spec = JSON.parse(readFileSync("./openapi.json", "utf-8"));
const nodes = await openapiTS(spec);
const types = astToString(nodes);

writeFileSync("./src/types.ts", types);
console.log("Generated src/types.ts");
