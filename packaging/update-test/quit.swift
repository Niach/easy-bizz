// Quits an app as its menu does: quit <pid>
import AppKit

let pid = pid_t(CommandLine.arguments[1])!
exit(NSRunningApplication(processIdentifier: pid)?.terminate() == true ? 0 : 1)
