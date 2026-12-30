# Only the explicit toolchain install and the first locked host-tools build run
# before dashboard-tools exists. Win32 interop supplies the Job and handle list
# that ProcessStartInfo cannot set at creation. A poll returns control to pwsh
# every few milliseconds so Ctrl+C unwinds the finally block.
function Initialize-StudioBootstrap {
    if ('DashboardSetup.Bootstrap' -as [type]) { return }
    Add-Type -TypeDefinition @'
using System;
using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.IO.Pipes;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;
using Microsoft.Win32.SafeHandles;

namespace DashboardSetup {
    public sealed class Bootstrap : IDisposable {
        // Windows x64 only. Native structure layouts and JOB_LIST requirements:
        // https://learn.microsoft.com/windows/win32/api/processthreadsapi/nf-processthreadsapi-updateprocthreadattribute
        [StructLayout(LayoutKind.Sequential)] struct Limits {
            public long processTime, jobTime;
            public uint flags;
            public UIntPtr minimum, maximum;
            public uint processes;
            public UIntPtr affinity;
            public uint priority, scheduling;
            public ulong reads, writes, other, readBytes, writtenBytes, otherBytes;
            public UIntPtr processMemory, jobMemory, peakProcessMemory, peakJobMemory;
        }
        [StructLayout(LayoutKind.Sequential)] struct Accounting {
            public long user, kernel, periodUser, periodKernel;
            public uint faults, total, active, terminated;
        }
        [StructLayout(LayoutKind.Sequential)] struct Startup {
            public uint size;
            public IntPtr reserved, desktop, title;
            public uint x, y, width, height, columns, rows, fill, flags;
            public ushort show, reservedSize;
            public IntPtr reservedPtr, input, output, error, attributes;
        }
        [StructLayout(LayoutKind.Sequential)] struct Info {
            public IntPtr process, thread;
            public uint pid, tid;
        }
        const string Kernel = "kernel32.dll";
        [DllImport(Kernel, SetLastError=true)] static extern SafeFileHandle CreateJobObjectW(IntPtr security, IntPtr name);
        [DllImport(Kernel, SetLastError=true)] static extern bool SetInformationJobObject(SafeFileHandle h, int kind, ref Limits data, int size);
        [DllImport(Kernel, SetLastError=true)] static extern bool QueryInformationJobObject(SafeFileHandle h, int kind, out Accounting data, int size, IntPtr used);
        [DllImport(Kernel, SetLastError=true)] static extern bool TerminateJobObject(SafeFileHandle h, uint code);
        [DllImport(Kernel, SetLastError=true)] static extern bool InitializeProcThreadAttributeList(IntPtr list, int count, int flags, ref IntPtr size);
        [DllImport(Kernel, SetLastError=true)] static extern bool UpdateProcThreadAttribute(IntPtr list, int flags, IntPtr key, IntPtr value, IntPtr size, IntPtr previous, IntPtr used);
        [DllImport(Kernel)] static extern void DeleteProcThreadAttributeList(IntPtr list);
        [DllImport(Kernel, SetLastError=true, CharSet=CharSet.Unicode, ExactSpelling=true)]
        static extern bool CreateProcessW(string exe, StringBuilder line, IntPtr security, IntPtr threadSecurity, bool inherit, uint flags, IntPtr env, string cwd, ref Startup startup, out Info info);
        [DllImport(Kernel, SetLastError=true)] static extern bool PeekNamedPipe(SafePipeHandle h, IntPtr buf, int size, IntPtr read, out uint available, IntPtr left);
        [DllImport(Kernel, SetLastError=true)] static extern uint WaitForSingleObject(SafeFileHandle h, uint wait);
        [DllImport(Kernel, SetLastError=true)] static extern bool GetExitCodeProcess(SafeFileHandle h, out uint code);

        readonly SafeFileHandle job;
        SafeFileHandle root;
        static void Check(bool success) {
            if (!success) throw new Win32Exception(Marshal.GetLastWin32Error());
        }

        public Bootstrap(string exe, string arguments, string cwd, AnonymousPipeServerStream output, AnonymousPipeServerStream error) {
            if (!Environment.Is64BitProcess || !Path.IsPathFullyQualified(exe) || !Path.IsPathFullyQualified(cwd) ||
                exe.Contains('"') || (exe + arguments + cwd).Contains('\0')) throw new ArgumentException("Invalid bootstrap command");
            job = CreateJobObjectW(IntPtr.Zero, IntPtr.Zero);
            Check(!job.IsInvalid);
            try {
                var limits = new Limits { flags = 0x2000 }; // KILL_ON_JOB_CLOSE
                Check(SetInformationJobObject(job, 9, ref limits, Marshal.SizeOf<Limits>()));
                using var input = new AnonymousPipeServerStream(PipeDirection.Out, HandleInheritability.Inheritable);
                var startup = new Startup {
                    size = (uint)Marshal.SizeOf<Startup>(), flags = 0x100, // USESTDHANDLES
                    input = input.ClientSafePipeHandle.DangerousGetHandle(),
                    output = output.ClientSafePipeHandle.DangerousGetHandle(),
                    error = error.ClientSafePipeHandle.DangerousGetHandle()
                };
                // Both attribute arrays remain allocated until DeleteProcThreadAttributeList.
                var size = IntPtr.Zero;
                if (InitializeProcThreadAttributeList(IntPtr.Zero, 2, 0, ref size) || size.ToInt64() <= 0 ||
                    Marshal.GetLastWin32Error() != 122) throw new Win32Exception(Marshal.GetLastWin32Error());
                var buffer = Marshal.AllocHGlobal(checked((int)size + 4 * IntPtr.Size));
                bool initialized = false;
                try {
                    startup.attributes = buffer;
                    Check(InitializeProcThreadAttributeList(buffer, 2, 0, ref size));
                    initialized = true;
                    var storage = IntPtr.Add(buffer, (int)size);
                    Marshal.Copy(new[] { job.DangerousGetHandle(), startup.input, startup.output, startup.error }, 0, storage, 4);
                    Check(UpdateProcThreadAttribute(buffer, 0, (IntPtr)0x2000D, storage, (IntPtr)IntPtr.Size, IntPtr.Zero, IntPtr.Zero));
                    Check(UpdateProcThreadAttribute(buffer, 0, (IntPtr)0x20002, IntPtr.Add(storage, IntPtr.Size), (IntPtr)(3 * IntPtr.Size), IntPtr.Zero, IntPtr.Zero));
                    // CREATE_NO_WINDOW | EXTENDED_STARTUPINFO_PRESENT. Inherit the parent environment.
                    var line = new StringBuilder("\"" + exe + "\" " + arguments);
                    Check(CreateProcessW(exe, line, IntPtr.Zero, IntPtr.Zero, true, 0x08080000, IntPtr.Zero, cwd, ref startup, out Info info));
                    root = new SafeFileHandle(info.process, true);
                    using var thread = new SafeFileHandle(info.thread, true);
                } finally {
                    if (initialized) DeleteProcThreadAttributeList(buffer);
                    Marshal.FreeHGlobal(buffer);
                }
                input.DisposeLocalCopyOfClientHandle();
                output.DisposeLocalCopyOfClientHandle();
                error.DisposeLocalCopyOfClientHandle();
            } catch {
                Dispose();
                throw;
            }
        }

        // No other reader accesses these pipes. A negative count is EOF, zero means idle.
        public static int Read(AnonymousPipeServerStream pipe, byte[] buffer) {
            if (!PeekNamedPipe(pipe.SafePipeHandle, IntPtr.Zero, 0, IntPtr.Zero, out uint count, IntPtr.Zero)) {
                if (Marshal.GetLastWin32Error() == 109) return -1; // ERROR_BROKEN_PIPE
                throw new Win32Exception(Marshal.GetLastWin32Error());
            }
            return count == 0 ? 0 : pipe.Read(buffer, 0, (int)Math.Min(count, (uint)buffer.Length));
        }
        public bool Exited() {
            uint state = WaitForSingleObject(root, 0);
            if (state == 258) return false;
            Check(state == 0);
            return true;
        }
        public uint ExitCode() {
            if (!Exited()) throw new InvalidOperationException("Bootstrap still running");
            Check(GetExitCodeProcess(root, out uint code));
            return code;
        }
        public void Dispose() {
            try {
                if (root == null || root.IsClosed) return;
                var clock = Stopwatch.StartNew();
                Check(TerminateJobObject(job, 1));
                while (true) {
                    Check(QueryInformationJobObject(job, 1, out Accounting data, Marshal.SizeOf<Accounting>(), IntPtr.Zero));
                    if (data.active == 0 && Exited()) break;
                    if (clock.ElapsedMilliseconds >= 5000) throw new TimeoutException("Bootstrap cleanup exceeded 5 seconds");
                    Thread.Sleep(5);
                }
            } finally {
                root?.Dispose();
                job.Dispose();
            }
        }
    }
}
'@
}

# Call only with fixed arguments from explicit Setup. No shell is involved.
function Invoke-StudioBootstrap {
    param(
        [Parameter(Mandatory)][string]$Repository,
        [Parameter(Mandatory)][string]$Executable,
        [Parameter(Mandatory)][string]$CommandLine,
        [ValidateRange(1,1800)][int]$Timeout = 1800,
        [ValidateRange(0,8388608)][int]$StreamLimit = 8388608
    )
    Initialize-StudioBootstrap
    $pipes = [Collections.Generic.List[IO.Pipes.AnonymousPipeServerStream]]::new()
    $child = $null
    try {
        foreach ($index in 0,1) {
            $pipes.Add([IO.Pipes.AnonymousPipeServerStream]::new([IO.Pipes.PipeDirection]::In, [IO.HandleInheritability]::Inheritable))
        }
        $bytes = [byte[]]::new(4096)
        $chars = [char[]]::new([Text.Encoding]::UTF8.GetMaxCharCount($bytes.Length))
        $decoders = @([Text.Encoding]::UTF8.GetDecoder(), [Text.Encoding]::UTF8.GetDecoder())
        $retained = @(0,0)
        $closed = @($false,$false)
        $clock = [Diagnostics.Stopwatch]::StartNew()
        $child = [DashboardSetup.Bootstrap]::new($Executable, $CommandLine, $Repository, $pipes[0], $pipes[1])
        while ($true) {
            $advanced = $false
            foreach ($index in 0,1) {
                if ($closed[$index]) { continue }
                $read = [DashboardSetup.Bootstrap]::Read($pipes[$index], $bytes)
                if ($read -eq 0) { continue }
                $advanced = $true
                $closed[$index] = $read -lt 0
                $available = [Math]::Max(0, $read)
                $accepted = [Math]::Min($available, ($StreamLimit - $retained[$index]))
                $retained[$index] += $accepted
                $length = $decoders[$index].GetChars($bytes, 0, $accepted, $chars, 0, $closed[$index])
                $text = [string]::new($chars, 0, $length) -replace '[\p{C}-[\n\t]]',''
                if ($index -eq 0) { [Console]::Out.Write($text) } else { [Console]::Error.Write($text) }
                if ($accepted -ne $available) {
                    $name = @('stdout','stderr')[$index]
                    throw "Bootstrap $name exceeded $StreamLimit bytes ($($available - $accepted) discarded, output incomplete)"
                }
            }
            if ($clock.Elapsed.TotalSeconds -ge $Timeout) { throw "Bootstrap exceeded $Timeout seconds" }
            if ($closed[0] -and $closed[1] -and $child.Exited()) { break }
            if (-not $advanced) { [Threading.Thread]::Sleep(5) }
        }
        $code = $child.ExitCode()
        if ($code -ne 0) { throw "Bootstrap failed (exit $code) for $([IO.Path]::GetFileName($Executable))" }
    } finally {
        try { if ($null -ne $child) { $child.Dispose() } }
        finally { foreach ($pipe in $pipes) { $pipe.Dispose() } }
    }
}
