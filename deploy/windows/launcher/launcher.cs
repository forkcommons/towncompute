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
// Signing adds zero padding to 8 bytes and then the certificate table, so the
// payload ends where the signed bytes end. Nothing else is looked at.
//
// The zip holds TownCompute-Setup-inner.exe, its -0.bin/-1.bin data files and
// the signed tc-uninstall.exe. On a successful install the launcher replaces
// Inno's unsigned uninstaller with tc-uninstall.exe.

using System;
using System.Diagnostics;
using System.IO;
using System.IO.Compression;
using System.Reflection;
using System.Runtime.InteropServices;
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
                long start;
                long length;
                if (!FindPayload(fs, out start, out length)) return Refuse(args);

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
            Log(error.ToString());
            if (temp != null)
            {
                try { Directory.Delete(temp, true); } catch { }
            }
            return 1;
        }
    }

    // Where the payload lies, or false when the file is not as it was built.
    // installer-version.ps1 holds the same rule.
    static bool FindPayload(FileStream fs, out long start, out long length)
    {
        start = 0;
        length = 0;
        try
        {
            long pe = BitConverter.ToUInt32(ReadAt(fs, 0x3C, 4), 0);
            byte[] coff = ReadAt(fs, pe, 24);
            int sections = BitConverter.ToUInt16(coff, 6);
            long optional = pe + 24;
            long sectionTable = optional + BitConverter.ToUInt16(coff, 20);
            bool plus = BitConverter.ToUInt16(ReadAt(fs, optional, 2), 0) == 0x20B;
            byte[] entry = ReadAt(fs, optional + (plus ? 112 : 96) + 32, 8);
            long tableAt = BitConverter.ToUInt32(entry, 0);
            long tableSize = BitConverter.ToUInt32(entry, 4);

            long programEnd = 0;
            for (int i = 0; i < sections; i++)
            {
                byte[] section = ReadAt(fs, sectionTable + 40 * i, 40);
                programEnd = Math.Max(programEnd,
                    (long)BitConverter.ToUInt32(section, 16) + BitConverter.ToUInt32(section, 20));
            }

            long end = fs.Length;
            int padding = 0;
            if (tableAt != 0 || tableSize != 0)
            {
                if (tableAt + tableSize != fs.Length || tableSize > 1024 * 1024) return false;
                // Nothing of ours belongs into the signature.
                byte[] table = ReadAt(fs, tableAt, (int)tableSize);
                for (int i = 0; i + Magic.Length <= table.Length; i++)
                {
                    if (IsMagic(table, i)) return false;
                }
                end = tableAt;
                padding = 7;
            }

            int take = (int)Math.Min(end, 16 + padding);
            byte[] tail = ReadAt(fs, end - take, take);
            for (int pad = 0; pad <= padding; pad++)
            {
                int at = take - pad - Magic.Length;
                if (at < 8) break;
                if (pad > 0 && tail[take - pad] != 0) break;
                if (!IsMagic(tail, at)) continue;
                long lengthAt = end - take + at - 8;
                length = BitConverter.ToInt64(tail, at - 8);
                if (length <= 0 || length > lengthAt - programEnd) return false;
                start = lengthAt - length;
                return true;
            }
            return false;
        }
        catch (IOException) { return false; }
        catch (ArgumentException) { return false; }
    }

    static bool IsMagic(byte[] bytes, int at)
    {
        for (int j = 0; j < Magic.Length; j++)
        {
            if (bytes[at + j] != Magic[j]) return false;
        }
        return true;
    }

    static byte[] ReadAt(Stream input, long offset, int count)
    {
        byte[] buffer = new byte[count];
        input.Seek(offset, SeekOrigin.Begin);
        ReadExactly(input, buffer, count);
        return buffer;
    }

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    static extern int MessageBoxW(IntPtr window, string text, string caption, uint type);

    static int Refuse(string[] args)
    {
        const string English =
            "This installer file is damaged or has been changed, so nothing was installed. Download it again.";
        const string Spanish =
            "Este archivo de instalaci\u00f3n est\u00e1 da\u00f1ado o ha sido modificado, por lo que no se " +
            "instal\u00f3 nada. Desc\u00e1rguelo de nuevo.";
        Log(English);
        // A silent run has no one to close a box.
        foreach (string arg in args)
        {
            if (arg.Equals("/SILENT", StringComparison.OrdinalIgnoreCase)
                || arg.Equals("/VERYSILENT", StringComparison.OrdinalIgnoreCase)) return 91;
        }
        MessageBoxW(IntPtr.Zero, English + "\n\n" + Spanish, "TownCompute", 0x10);
        return 91;
    }

    static void Log(string text)
    {
        try
        {
            string log = Path.Combine(
                Environment.GetFolderPath(Environment.SpecialFolder.CommonApplicationData),
                "TownCompute-install-error.log");
            File.AppendAllText(log, DateTime.Now.ToString("o") + " " + text + Environment.NewLine);
        }
        catch { }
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
