using System;
using System.Diagnostics;
using System.IO;
using System.IO.Compression;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;

internal static class Program
{
    [DllImport("kernel32.dll")]
    private static extern bool SetConsoleOutputCP(uint codePage);

    [DllImport("kernel32.dll")]
    private static extern bool SetConsoleCP(uint codePage);

    private static int Main(string[] args)
    {
        try
        {
            SetConsoleOutputCP(65001);
            SetConsoleCP(65001);
            Console.OutputEncoding = new UTF8Encoding(false);
        }
        catch
        {
            /* 部分终端不支持 UTF-8，继续执行 */
        }
        Console.Title = "发票报销管家";

        try
        {
            string exePath = Assembly.GetExecutingAssembly().Location;
            string exeDir = Path.GetDirectoryName(exePath);
            string hash = ComputePayloadHash();
            string runtimeRoot = Environment.GetEnvironmentVariable("INVOICE_PORTABLE_RUNTIME_DIR");
            if (string.IsNullOrEmpty(runtimeRoot))
            {
                runtimeRoot = Path.Combine(
                    Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
                    "InvoiceManager"
                );
            }
            string appDir = Path.Combine(runtimeRoot, "app-" + hash.Substring(0, 12));
            string nodeExe = Path.Combine(appDir, "runtime", "node.exe");
            string serverJs = Path.Combine(appDir, "app", "server.mjs");
            string readyMarker = Path.Combine(appDir, ".ready");

            if (!File.Exists(readyMarker) || !File.Exists(nodeExe) || !File.Exists(serverJs))
            {
                Console.WriteLine("首次启动：正在解压运行环境（约 90 MB，请稍候）...");
                if (Directory.Exists(appDir))
                {
                    try { Directory.Delete(appDir, true); }
                    catch { /* 目录可能被占用，下面覆盖解压 */ }
                }
                ExtractPayload(appDir);
                File.WriteAllText(readyMarker, "ok");
                Console.WriteLine("运行环境已准备好。");
            }

            string home = ChooseHome(exeDir);
            Directory.CreateDirectory(home);

            ProcessStartInfo startInfo = new ProcessStartInfo();
            startInfo.FileName = nodeExe;
            startInfo.Arguments = "--disable-warning=ExperimentalWarning \"" + serverJs + "\"";
            startInfo.WorkingDirectory = Path.Combine(appDir, "app");
            startInfo.UseShellExecute = false;
            startInfo.CreateNoWindow = false;
            startInfo.EnvironmentVariables["INVOICE_HOME"] = home;

            Process child = Process.Start(startInfo);
            if (child == null) throw new InvalidOperationException("无法启动 Node.js 运行时");

            Console.CancelKeyPress += delegate(object sender, ConsoleCancelEventArgs e)
            {
                e.Cancel = true;
            };

            child.WaitForExit();
            return child.ExitCode;
        }
        catch (Exception ex)
        {
            Console.WriteLine();
            Console.WriteLine("启动失败：" + ex.Message);
            Console.WriteLine("按任意键关闭窗口...");
            try { Console.ReadKey(true); } catch { }
            return 1;
        }
    }

    private static string ChooseHome(string exeDir)
    {
        string overrideHome = Environment.GetEnvironmentVariable("INVOICE_HOME");
        if (!string.IsNullOrEmpty(overrideHome)) return Path.GetFullPath(overrideHome);
        if (CanWrite(exeDir)) return exeDir;
        string fallback = Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
            "InvoiceManager",
            "home"
        );
        Directory.CreateDirectory(fallback);
        return fallback;
    }

    private static bool CanWrite(string dir)
    {
        try
        {
            Directory.CreateDirectory(dir);
            string probe = Path.Combine(dir, ".write-test-" + Guid.NewGuid().ToString("N"));
            File.WriteAllText(probe, "ok");
            File.Delete(probe);
            return true;
        }
        catch
        {
            return false;
        }
    }

    private static string ComputePayloadHash()
    {
        Stream stream = Assembly.GetExecutingAssembly().GetManifestResourceStream("payload.zip");
        if (stream == null) throw new InvalidOperationException("内置运行环境缺失");
        using (stream)
        using (SHA256 sha = SHA256.Create())
        {
            byte[] hash = sha.ComputeHash(stream);
            StringBuilder builder = new StringBuilder();
            for (int i = 0; i < hash.Length; i++) builder.Append(hash[i].ToString("x2"));
            return builder.ToString();
        }
    }

    private static void ExtractPayload(string targetDir)
    {
        Directory.CreateDirectory(targetDir);
        string root = Path.GetFullPath(targetDir);
        if (!root.EndsWith(Path.DirectorySeparatorChar.ToString()))
        {
            root += Path.DirectorySeparatorChar;
        }

        using (Stream stream = Assembly.GetExecutingAssembly().GetManifestResourceStream("payload.zip"))
        using (ZipArchive archive = new ZipArchive(stream, ZipArchiveMode.Read))
        {
            foreach (ZipArchiveEntry entry in archive.Entries)
            {
                string destination = Path.GetFullPath(Path.Combine(targetDir, entry.FullName));
                if (!destination.StartsWith(root, StringComparison.OrdinalIgnoreCase))
                {
                    throw new InvalidOperationException("运行环境压缩包路径非法");
                }
                if (entry.FullName.EndsWith("/"))
                {
                    Directory.CreateDirectory(destination);
                    continue;
                }
                Directory.CreateDirectory(Path.GetDirectoryName(destination));
                using (Stream source = entry.Open())
                using (FileStream target = File.Create(destination))
                {
                    source.CopyTo(target);
                }
            }
        }
    }
}
