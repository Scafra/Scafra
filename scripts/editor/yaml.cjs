// Asks the language server that VS Code uses for YAML about application.yaml.
//
//     node yaml.cjs <directory with scafra.schema.json>
const { spawn } = require("node:child_process");
const path = require("node:path");
const { pathToFileURL } = require("node:url");
const { createRequire } = require("node:module");

// The packages are in the directory that the script installed them in.
const need = createRequire(path.join(process.cwd(), "index.js"));
const rpc = need("vscode-jsonrpc/node");
const directory = path.resolve(process.argv[2]);

const text = `# yaml-language-server: $schema=scafra.schema.json
server:
  port: eight
  prot: 80
  
data:
  max_connections: 5
`;

const server = spawn("node", [
  "node_modules/yaml-language-server/bin/yaml-language-server",
  "--stdio",
]);
const connection = rpc.createMessageConnection(
  new rpc.StreamMessageReader(server.stdout),
  new rpc.StreamMessageWriter(server.stdin),
);
const uri = pathToFileURL(path.join(directory, "application.yaml")).href;
const diagnostics = new Promise((found) => {
  connection.onNotification("textDocument/publishDiagnostics", (sent) => {
    if (sent.diagnostics.length > 0) found(sent.diagnostics);
  });
});
connection.onRequest("workspace/configuration", () => [
  { validate: true, hover: true, completion: true },
  {},
  {},
  {},
  {},
]);
connection.onRequest("client/registerCapability", () => null);
connection.listen();

function expect(condition, what, seen) {
  if (!condition) {
    console.error(`${what}: ${JSON.stringify(seen)}`);
    process.exit(1);
  }
}

setTimeout(() => {
  console.error("the language server did not answer");
  process.exit(1);
}, 30_000).unref();

(async () => {
  await connection.sendRequest("initialize", {
    processId: process.pid,
    rootUri: pathToFileURL(directory).href,
    capabilities: { workspace: { configuration: true } },
  });
  connection.sendNotification("initialized", {});
  connection.sendNotification("textDocument/didOpen", {
    textDocument: { uri, languageId: "yaml", version: 1, text },
  });
  const problems = (await diagnostics).map(
    (problem) => `${problem.range.start.line + 1}: ${problem.message}`,
  );
  expect(problems.some((problem) => problem.startsWith("3: Incorrect type")), "a wrong type", problems);
  expect(problems.some((problem) => problem.startsWith("4: Property prot")), "a wrong name", problems);

  const at = (line, character) => ({ textDocument: { uri }, position: { line, character } });
  const hover = await connection.sendRequest("textDocument/hover", at(6, 5));
  expect(JSON.stringify(hover).includes("How many connections"), "an explanation", hover);
  const offered = await connection.sendRequest("textDocument/completion", at(4, 2));
  const names = offered.items.map((item) => item.label);
  expect(names.includes("host") && names.includes("cors"), "the names of settings", names);

  console.log("the editor finds mistakes, explains settings and completes names");
  server.kill();
  process.exit(0);
})();
