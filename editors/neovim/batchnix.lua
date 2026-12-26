-- Load this file after nvim-dap. Existing configurations remain available.
local dap = require("dap")
dap.adapters.batchnix = {
  type = "executable",
  command = "batchnix",
  args = { "--dap" },
}

dap.configurations.dosbatch = dap.configurations.dosbatch or {}
table.insert(dap.configurations.dosbatch, {
  type = "batchnix",
  request = "launch",
  name = "Debug current batch file",
  program = "${file}",
  cwd = "${fileDirname}",
  args = {},
  stopOnEntry = true,
  console = "integratedTerminal",
})
