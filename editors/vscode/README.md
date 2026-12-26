# Batchnix Debugger

Install [Batchnix](https://github.com/ostrich/batchnix) and make it available on
PATH, or set `batchnix.executable` to its absolute path in User Settings.
Open a trusted workspace, select a saved `.bat` or `.cmd` file and press F5.
Choose **Batchnix**. The integrated terminal handles script input and output.

Use the Variables pane to inspect arguments, FOR bindings, expansion and
environment values. The Debug Console accepts names such as `%1` and `%path%`.
Explicit `exec` and `exec!` commands can modify files and start processes.

See the [debugger guide](https://github.com/ostrich/batchnix/blob/master/docs/debugger.md)
for launch options and debugging semantics.
