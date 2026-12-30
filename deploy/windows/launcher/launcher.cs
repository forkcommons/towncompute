// TownCompute single-file installer launcher.
//
// Windows Sandbox (and Windows 11 with Smart App Control) blocks the unsigned
// setup engine Inno Setup extracts when it uses its setup loader. This launcher
// is signed, carries a no-loader Inno installer as appended data, extracts it to
// a private folder and runs it. A no-loader installer never extracts an unsigned
// engine, so Code Integrity allows it.
//
// Payload format appended to this exe:
//   <zip bytes> <int64 little-endian length> "TCSFX001"
//
// The zip holds TownCompute-Setup-inner.exe, its -0.bin/-1.bin data files and
// the signed tc-uninstall.exe. On a successful install the launcher replaces
// Inno's unsigned uninstaller with tc-uninstall.exe.

using System;
using System.Diagnostics;
using System.IO;
using System.IO.Compression;
using System.Reflection;
using System.Security.AccessControl;
using System.Security.Principal;
using System.Text;

static class Launcher
{
    static readonly byte[] Magic = Encoding.ASCII.GetBytes("TCSFX001");

    [STAThread]
    static int Main(string[] args)
    {
        string temp = null;
        try
        {
            string self = Assembly.GetExecutingAssembly().Location;
            string payloadZip;
            using (FileStream fs = new FileStream(self, FileMode.Open, FileAccess.Read))
            {
                if (fs.Length < 16) return 90;
                // Authenticode signing appends its signature after our trailer,
                // so find the last TCSFX001 marker instead of assuming EOF.
                int scan = (int)Math.Min(fs.Length, 2 * 1024 * 1024);
                byte[] window = new byte[scan];
                fs.Seek(fs.Length - scan, SeekOrigin.Begin);
                ReadExactly(fs, window, scan);
                int marker = -1;
                for (int i = window.Length - Magic.Length; i >= 0; i--)
                {
                    bool match = true;
                    for (int j = 0; j < Magic.Length; j++)
                    {
                        if (window[i + j] != Magic[j]) { match = false; break; }
                    }
                    if (match) { marker = i; break; }
                }
                if (marker < 8) return 91;
                long length = BitConverter.ToInt64(window, marker - 8);
                long start = (fs.Length - scan) + marker - 8 - length;
                if (start < 0) return 92;

                temp = CreatePrivateFolder();
                payloadZip = Path.Combine(temp, "payload.zip");
                fs.Seek(start, SeekOrigin.Begin);
                using (FileStream output = File.Create(payloadZip))
                {
                    CopyBytes(fs, output, length);
                }
            }

            string extractDir = Path.Combine(temp, "setup");
            ZipFile.ExtractToDirectory(payloadZip, extractDir);
            File.Delete(payloadZip);

            string inner = Path.Combine(extractDir, "TownCompute-Setup-inner.exe");
            if (!File.Exists(inner))
            {
                string[] candidates = Directory.GetFiles(extractDir, "*Setup*.exe");
                if (candidates.Length == 1) inner = candidates[0];
            }
            if (!File.Exists(inner)) return 93;

            ProcessStartInfo psi = new ProcessStartInfo(inner);
            psi.Arguments = JoinArguments(args);
            psi.UseShellExecute = false;
            Process install = Process.Start(psi);
            install.WaitForExit();

            // 9 (towncompute.iss): the files are installed, only the setup step
            // failed, so the uninstaller must still be replaced. The caller gets
            // the inner installer's exit code either way.
            if (install.ExitCode == 0 || install.ExitCode == 9)
            {
                // Replace Inno's unsigned uninstaller so Add/Remove Programs runs
                // a signed binary that Code Integrity will allow.
                string appDir = Path.Combine(
                    Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles),
                    "TownCompute");
                string signedUninstaller = Path.Combine(extractDir, "tc-uninstall.exe");
                string target = Path.Combine(appDir, "unins000.exe");
                if (File.Exists(signedUninstaller) && Directory.Exists(appDir))
                {
                    try { File.Copy(signedUninstaller, target, true); }
                    catch { }
                }
            }

            try { Directory.Delete(temp, true); } catch { }
            return install.ExitCode;
        }
        catch (Exception error)
        {
            try
            {
                string log = Path.Combine(
                    Environment.GetFolderPath(Environment.SpecialFolder.CommonApplicationData),
                    "TownCompute-install-error.log");
                File.AppendAllText(log, DateTime.Now.ToString("o") + " " + error + Environment.NewLine);
            }
            catch { }
            if (temp != null)
            {
                try { Directory.Delete(temp, true); } catch { }
            }
            return 1;
        }
    }

    // The setup runs with administrator rights, so only SYSTEM and Administrators
    // may use the folder it runs from. The rights are set in the step that makes
    // the folder. It is not inside the data folder: that one does not exist yet
    // on a new computer, and configure.ps1 sets its rights.
    static string CreatePrivateFolder()
    {
        DirectorySecurity security = new DirectorySecurity();
        security.SetAccessRuleProtection(true, false);
        foreach (WellKnownSidType account in new WellKnownSidType[] {
            WellKnownSidType.LocalSystemSid, WellKnownSidType.BuiltinAdministratorsSid })
        {
            security.AddAccessRule(new FileSystemAccessRule(
                new SecurityIdentifier(account, null), FileSystemRights.FullControl,
                InheritanceFlags.ContainerInherit | InheritanceFlags.ObjectInherit,
                PropagationFlags.None, AccessControlType.Allow));
        }
        string path = Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.CommonApplicationData),
            "TownCompute-installer-" + Guid.NewGuid().ToString("N"));
        if (Directory.Exists(path)) throw new IOException("the folder exists: " + path);
        Directory.CreateDirectory(path, security);
        return path;
    }

    static void ReadExactly(Stream input, byte[] buffer, int count)
    {
        int offset = 0;
        while (offset < count)
        {
            int read = input.Read(buffer, offset, count - offset);
            if (read <= 0) throw new EndOfStreamException();
            offset += read;
        }
    }

    static void CopyBytes(Stream input, Stream output, long count)
    {
        byte[] buffer = new byte[81920];
        while (count > 0)
        {
            int read = input.Read(buffer, 0, (int)Math.Min(buffer.Length, count));
            if (read <= 0) throw new EndOfStreamException();
            output.Write(buffer, 0, read);
            count -= read;
        }
    }

    static string JoinArguments(string[] args)
    {
        StringBuilder builder = new StringBuilder();
        foreach (string arg in args)
        {
            if (builder.Length > 0) builder.Append(' ');
            if (arg.Length > 0 && arg.IndexOfAny(new char[] { ' ', '\t', '"' }) < 0)
            {
                builder.Append(arg);
            }
            else
            {
                builder.Append('"');
                builder.Append(arg.Replace("\\", "\\\\").Replace("\"", "\\\""));
                builder.Append('"');
            }
        }
        return builder.ToString();
    }
}
