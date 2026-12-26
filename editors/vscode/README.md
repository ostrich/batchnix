# Batchnix Debugger

1. Put [Batchnix](https://github.com/ostrich/batchnix) on PATH or set
   `batchnix.executable` to its absolute path in VS Code User Settings.
2. Open a saved `.bat` or `.cmd` file in a trusted workspace.
3. Press **F5** and choose **Batchnix**. Execution pauses at the first command.

Use **Variables** to inspect arguments, FOR bindings, expansion and the
environment. Enter `%1` or `%path%` in the **Debug Console**. Answer script
prompts in the **Terminal**. The script and explicit `exec` or `exec!`
commands can modify files and start programs.

## Launch configuration

To pass arguments or change the working directory, use `.vscode/launch.json`.

```json
{
  "version": "0.2.0",
  "configurations": [{
    "type": "batchnix",
    "request": "launch",
    "name": "Debug current batch file",
    "program": "${file}",
    "cwd": "${fileDirname}",
    "args": ["release"],
    "stopOnEntry": true,
    "console": "integratedTerminal"
  }]
}
```

See the [debugger guide](https://github.com/ostrich/batchnix/blob/master/docs/debugger.md)
for breakpoint conditions, expansion timing and adapter settings.
