using System;
using System.Drawing;
using System.Runtime.InteropServices;
using System.Windows.Forms;

/// <summary>创建仅含合成文字的原生 RichEdit 窗口，供选区采集验收。</summary>
public static class PromptlyNativeRichEdit
{
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode)]
    private static extern IntPtr LoadLibrary(string name);

    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern IntPtr CreateWindowEx(int ex, string cls, string text, int style,
        int x, int y, int width, int height, IntPtr parent, IntPtr menu, IntPtr instance, IntPtr param);

    [DllImport("user32.dll")]
    private static extern IntPtr SetFocus(IntPtr hwnd);

    /// <summary>启动测试窗口；不访问剪贴板、用户文档或网络。</summary>
    [STAThread]
    public static void Main()
    {
        Application.EnableVisualStyles();
        if (LoadLibrary("msftedit.dll") == IntPtr.Zero)
            throw new Exception("RichEdit 库加载失败");

        Form form = new Form();
        form.Text = "Promptly 原生 RichEdit 验收";
        form.Size = new Size(720, 360);
        form.Shown += delegate {
            // 使用系统 RichEdit50W，避免将 WinForms 包装控件的可访问性表现当作通用结果。
            IntPtr hwnd = CreateWindowEx(0, "RICHEDIT50W",
                "修复页面登录问题，保留现有数据。\r\n不要修改数据库结构。",
                unchecked((int)0x50001044), 10, 10, 660, 220,
                form.Handle, IntPtr.Zero, IntPtr.Zero, IntPtr.Zero);
            if (hwnd == IntPtr.Zero) throw new Exception("RichEdit 控件创建失败");
            SetFocus(hwnd);
        };
        Application.Run(form);
    }
}
