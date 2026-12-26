// The interpreter implements DAP. Keep editor defaults and discovery here.
const vscode = require("vscode");
const path = require("node:path");

exports.activate = function (context) {
    context.subscriptions.push(
        vscode.debug.registerDebugConfigurationProvider("batchnix", {
            resolveDebugConfiguration(folder, config) {
                if (!config.type && vscode.window.activeTextEditor?.document.languageId === "bat") {
                    config = {
                        type: "batchnix", request: "launch", name: "Debug current batch file",
                        program: "${file}", cwd: "${fileDirname}", stopOnEntry: true
                    };
                }
                config.console ??= "integratedTerminal";
                return config;
            }
        }),
        vscode.debug.registerDebugAdapterDescriptorFactory("batchnix", {
            createDebugAdapterDescriptor() {
                const executable = vscode.workspace.getConfiguration("batchnix").get("executable");
                if (executable !== "batchnix" && !path.isAbsolute(executable)) {
                    throw new Error("Set batchnix.executable to an absolute path or batchnix.");
                }
                return new vscode.DebugAdapterExecutable(executable, ["--dap"]);
            }
        })
    );
};
