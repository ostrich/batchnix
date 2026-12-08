# START launch fixtures

`start_probe.rs` is a small child executable used to check arguments, working directory, and environment. The asynchronous test requires the parent to release the child by creating a file. That handshake checks ordering without a timing threshold. All test helpers run in disposable directories.
