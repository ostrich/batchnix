// Invoked by Code's extension test host in a disposable workspace.
const vscode = require("vscode");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");

exports.run = async function () {
    const folder = vscode.workspace.workspaceFolders[0];
    const cwd = folder.uri.fsPath;
    const program = path.join(cwd, "probe.cmd");
    const editor = await vscode.window.showTextDocument(vscode.Uri.file(program));
    assert.equal(editor.document.languageId, "bat");
    const stops = [];
    let timer;
    const finished = new Promise((resolve, reject) => {
        timer = setTimeout(() => reject(new Error("Debugger timed out")), 30000);
        vscode.debug.registerDebugAdapterTrackerFactory("batchnix", {
            createDebugAdapterTracker(session) {
                return {
                    async onDidSendMessage(message) {
                        try {
                            if (message.event === "stopped") {
                                const threadId = message.body.threadId;
                                const stack = await session.customRequest("stackTrace", {threadId});
                                stops.push(stack.stackFrames[0].line);
                                await session.customRequest(stops.length === 1 ? "next" : "continue", {threadId});
                            }
                            if (message.event === "terminated") resolve();
                        } catch (error) {
                            reject(error);
                        }
                    }
                };
            }
        });
    });
    assert.ok(await vscode.debug.startDebugging(folder, {
        type: "batchnix", request: "launch", name: "Batchnix test", program, cwd, stopOnEntry: true
    }));
    await finished;
    clearTimeout(timer);
    assert.deepEqual(stops, [1, 2]);
    assert.equal(fs.readFileSync(path.join(cwd, "result.txt"), "utf8").trim(), "done");
    fs.writeFileSync(path.join(cwd, "verified.txt"), stops.join(","));
    console.log("PASS VS Code debugger");
};
