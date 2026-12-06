// TownCompute uninstaller. Installed over Inno Setup's unsigned uninstaller so
// Code Integrity (Windows Sandbox, Smart App Control) lets it run.
//
// Stops the hub and removes the scheduled task, the Postgres service, the
// install folder and the Add/Remove Programs entry. Hub data survives unless
// the user answers Yes or the command line has /REMOVEDATA=1.

using System;
using System.Diagnostics;
using System.IO;
using System.Reflection;
using System.Windows.Forms;
using Microsoft.Win32;

static class Uninstaller
{
    const string AppKey = @"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\{6B0E2A8E-5A4B-4B7E-9D3A-7A1C2F0B9E12}_is1";

    [STAThread]
    static int Main(string[] args)
    {
        string dir = Path.GetDirectoryName(Assembly.GetExecutingAssembly().Location);
        bool silent = Has(args, "/VERYSILENT") || Has(args, "/SILENT") || Has(args, "/S");
        bool removeData = Has(args, "/REMOVEDATA=1");

        if (!silent && !removeData)
        {
            DialogResult answer = MessageBox.Show(
                "Also remove the hub database, configuration and logs?" + Environment.NewLine +
                "Choose No to keep them for a later reinstall.",
                "TownCompute", MessageBoxButtons.YesNo, MessageBoxIcon.Question);
            removeData = answer == DialogResult.Yes;
        }

        string script = Path.Combine(dir, "scripts", "uninstall.ps1");
        if (File.Exists(script))
        {
            string arguments = "-NoProfile -ExecutionPolicy Bypass -File \"" + script +
                "\" -InstallDir \"" + dir + "\"" + (removeData ? " -RemoveData" : "");
            ProcessStartInfo psi = new ProcessStartInfo("powershell.exe", arguments);
            psi.UseShellExecute = false;
            psi.CreateNoWindow = true;
            psi.WindowStyle = ProcessWindowStyle.Hidden;
            Process stop = Process.Start(psi);
            stop.WaitForExit();
            // A failed stop/cleanup is a failed uninstall: report it and leave
            // the files and Add/Remove Programs entry in place for a retry.
            if (stop.ExitCode != 0)
            {
                if (!silent)
                {
                    MessageBox.Show(
                        "TownCompute could not be stopped cleanly, so it was not removed." + Environment.NewLine +
                        "See C:\\ProgramData\\TownCompute\\logs and try again.",
                        "TownCompute", MessageBoxButtons.OK, MessageBoxIcon.Error);
                }
                return stop.ExitCode;
            }
        }

        try { Registry.LocalMachine.DeleteSubKeyTree(AppKey, false); } catch { }

        try
        {
            string group = Path.Combine(
                Environment.GetFolderPath(Environment.SpecialFolder.CommonStartMenu),
                "Programs", "TownCompute");
            if (Directory.Exists(group)) Directory.Delete(group, true);
        }
        catch { }

        try
        {
            ProcessStartInfo cleanup = new ProcessStartInfo(
                "cmd.exe", "/c ping -n 3 127.0.0.1 >nul & rmdir /s /q \"" + dir + "\"");
            cleanup.UseShellExecute = false;
            cleanup.CreateNoWindow = true;
            cleanup.WindowStyle = ProcessWindowStyle.Hidden;
            Process.Start(cleanup);
        }
        catch { }

        return 0;
    }

    static bool Has(string[] args, string value)
    {
        foreach (string arg in args)
        {
            if (string.Equals(arg, value, StringComparison.OrdinalIgnoreCase)) return true;
        }
        return false;
    }
}
