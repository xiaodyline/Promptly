using System;
using System.Drawing;
using System.Windows.Forms;

/// <summary>提供仅含合成文本的富文本与密码控件，用于人工验收选区采集。</summary>
public static class PromptlyRichTextAcceptance
{
    /// <summary>启动独立窗口；不会访问剪贴板、用户文档或网络。</summary>
    [STAThread]
    public static void Main()
    {
        Application.EnableVisualStyles();
        Form form = new Form();
        form.Text = "Promptly RichText 验收窗口";
        form.Size = new Size(720, 380);
        RichTextBox editor = new RichTextBox();
        editor.Name = "SyntheticRichText";
        editor.AccessibleName = "合成富文本编辑器";
        editor.Text = "修复页面登录问题，保留现有数据。\n不要修改数据库结构。";
        editor.Dock = DockStyle.Top;
        editor.Height = 180;
        TextBox password = new TextBox();
        password.AccessibleName = "合成密码输入框";
        password.UseSystemPasswordChar = true;
        password.Text = "PromptlyFakePassword123";
        password.Dock = DockStyle.Top;
        form.Controls.Add(password);
        form.Controls.Add(editor);
        form.Shown += delegate { editor.Focus(); };
        Application.Run(form);
    }
}
