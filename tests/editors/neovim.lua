-- Use a clean editor with the published example and a real integrated terminal.
vim.opt.runtimepath:prepend(vim.env.NVIM_DAP)
vim.cmd("edit probe.cmd")
dofile(vim.env.BATCHNIX_ROOT .. "/editors/neovim/batchnix.lua")
local dap = require("dap")
local finished, stopped, failure = false, 0, nil
dap.listeners.after.event_stopped["test"] = function(session, body)
  stopped = stopped + 1
  session:request("stackTrace", {threadId = body.threadId}, function(err, result)
    if err or result.stackFrames[1].line ~= stopped then
      failure = vim.inspect(err or result)
      return
    end
    if stopped == 1 then
      session:request("next", {threadId = body.threadId})
    else
      session:request("continue", {threadId = body.threadId})
    end
  end)
end
dap.listeners.before.event_terminated["test"] = function()
  finished = true
end
dap.run(dap.configurations.dosbatch[#dap.configurations.dosbatch])
vim.wait(20000, function() return finished or failure end)
assert(not failure and finished and stopped == 2, failure or "Failed after " .. stopped .. " stops")
assert(vim.fn.readfile("result.txt")[1] == "done")
print("PASS Neovim debugger")
