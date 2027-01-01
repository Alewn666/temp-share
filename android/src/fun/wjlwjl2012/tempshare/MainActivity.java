package fun.wjlwjl2012.tempshare;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.database.Cursor;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.net.Uri;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.provider.OpenableColumns;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.Button;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.ProgressBar;
import android.widget.TextView;
import android.widget.Toast;

import org.json.JSONArray;
import org.json.JSONObject;

import java.text.SimpleDateFormat;
import java.util.Date;
import java.util.Locale;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.function.IntConsumer;

/** 临时分享安卓端：上传、管理（列表/删除）、设置。 */
public class MainActivity extends Activity {

    private static final String DEFAULT_SERVER = "https://wjlwjl2012.fun/share";
    private static final String DEFAULT_TOKEN = "";

    private static final int REQ_PICK = 1001;
    private static final int[] EXP_VALS = {3600, 86400, 259200, 604800};
    private static final String[] EXP_TXT = {"1 小时", "1 天", "3 天", "7 天"};
    private static final int[] DL_VALS = {1, 3, 10, 0};
    private static final String[] DL_TXT = {"1 次", "3 次", "10 次", "不限"};

    private static final int COLOR_PRIMARY = 0xFF2563EB;
    private static final int COLOR_MUTED = 0xFF64748B;
    private static final int COLOR_TEXT = 0xFF0F172A;

    private SharedPreferences prefs;
    private final ExecutorService pool = Executors.newSingleThreadExecutor();
    private final Handler ui = new Handler(Looper.getMainLooper());

    // 标签 / 页面
    private TextView tabUpload, tabManage, tabSettings;
    private View pageUpload, pageManage, pageSettings;

    // 上传页
    private TextView btnPick, fileInfo, progTxt, resName, resLink;
    private LinearLayout segExp, segDl, resultCard;
    private EditText etPwd;
    private ProgressBar prog;
    private Button btnUpload;
    private Uri pickedUri;
    private String pickedName = "";
    private long pickedSize = -1;
    private int expIdx = 1;
    private int dlIdx = 0;
    private boolean uploading = false;
    private String lastUrl = "";

    // 管理页
    private TextView mSummary, mEmpty;
    private LinearLayout mList;
    private boolean manageLoading = false;

    // 设置页
    private EditText edServer, edToken;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        prefs = getSharedPreferences("cfg", MODE_PRIVATE);
        setContentView(R.layout.activity_main);

        tabUpload = (TextView) findViewById(R.id.tabUpload);
        tabManage = (TextView) findViewById(R.id.tabManage);
        tabSettings = (TextView) findViewById(R.id.tabSettings);
        pageUpload = findViewById(R.id.pageUpload);
        pageManage = findViewById(R.id.pageManage);
        pageSettings = findViewById(R.id.pageSettings);

        setupTabs();
        setupUpload();
        setupManage();
        setupSettings();
        showTab(0);
    }

    @Override
    protected void onDestroy() {
        super.onDestroy();
        pool.shutdownNow();
    }

    // ---------------- 标签切换 ----------------

    private void setupTabs() {
        tabUpload.setOnClickListener(v -> showTab(0));
        tabManage.setOnClickListener(v -> showTab(1));
        tabSettings.setOnClickListener(v -> showTab(2));
    }

    private void showTab(int idx) {
        pageUpload.setVisibility(idx == 0 ? View.VISIBLE : View.GONE);
        pageManage.setVisibility(idx == 1 ? View.VISIBLE : View.GONE);
        pageSettings.setVisibility(idx == 2 ? View.VISIBLE : View.GONE);
        styleTab(tabUpload, idx == 0);
        styleTab(tabManage, idx == 1);
        styleTab(tabSettings, idx == 2);
        if (idx == 1) {
            loadManage();
        } else if (idx == 2) {
            fillSettings();
        }
    }

    private void styleTab(TextView tv, boolean on) {
        tv.setTextColor(on ? COLOR_PRIMARY : COLOR_MUTED);
        tv.setTypeface(null, on ? Typeface.BOLD : Typeface.NORMAL);
    }

    // ---------------- 上传页 ----------------

    private void setupUpload() {
        btnPick = (TextView) findViewById(R.id.btnPick);
        fileInfo = (TextView) findViewById(R.id.fileInfo);
        segExp = (LinearLayout) findViewById(R.id.segExp);
        segDl = (LinearLayout) findViewById(R.id.segDl);
        etPwd = (EditText) findViewById(R.id.etPwd);
        prog = (ProgressBar) findViewById(R.id.prog);
        progTxt = (TextView) findViewById(R.id.progTxt);
        btnUpload = (Button) findViewById(R.id.btnUpload);
        resultCard = (LinearLayout) findViewById(R.id.resultCard);
        resName = (TextView) findViewById(R.id.resName);
        resLink = (TextView) findViewById(R.id.resLink);

        buildSeg(segExp, EXP_TXT, expIdx, i -> expIdx = i);
        buildSeg(segDl, DL_TXT, dlIdx, i -> dlIdx = i);

        btnUpload.setEnabled(false);
        btnUpload.setAlpha(0.55f);

        btnPick.setOnClickListener(v -> {
            if (uploading) {
                return;
            }
            Intent it = new Intent(Intent.ACTION_OPEN_DOCUMENT);
            it.addCategory(Intent.CATEGORY_OPENABLE);
            it.setType("*/*");
            try {
                startActivityForResult(it, REQ_PICK);
            } catch (Exception e) {
                toast("没有可用的文件选择器");
            }
        });

        btnUpload.setOnClickListener(v -> startUpload());
        findViewById(R.id.btnCopy).setOnClickListener(v -> copyLink());
        findViewById(R.id.btnShare).setOnClickListener(v -> shareLink());
        findViewById(R.id.btnOpen).setOnClickListener(v -> openLink());
    }

    private void buildSeg(LinearLayout box, String[] labels, int selected, IntConsumer onPick) {
        box.removeAllViews();
        final TextView[] items = new TextView[labels.length];
        for (int i = 0; i < labels.length; i++) {
            final int idx = i;
            TextView tv = new TextView(this);
            tv.setText(labels[i]);
            tv.setGravity(Gravity.CENTER);
            tv.setTextSize(13);
            tv.setPadding(dp(2), dp(9), dp(2), dp(9));
            LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f);
            lp.setMargins(dp(3), 0, dp(3), 0);
            tv.setLayoutParams(lp);
            tv.setOnClickListener(v -> {
                for (int j = 0; j < items.length; j++) {
                    styleSeg(items[j], j == idx);
                }
                onPick.accept(idx);
            });
            items[i] = tv;
            box.addView(tv);
        }
        for (int j = 0; j < items.length; j++) {
            styleSeg(items[j], j == selected);
        }
    }

    private void styleSeg(TextView tv, boolean on) {
        GradientDrawable g = new GradientDrawable();
        g.setCornerRadius(dp(10));
        g.setColor(on ? 0xFFEEF4FF : 0x00000000);
        g.setStroke(dp(1), on ? COLOR_PRIMARY : 0xFFE2E8F0);
        tv.setBackground(g);
        tv.setTextColor(on ? COLOR_PRIMARY : COLOR_MUTED);
        tv.setTypeface(null, on ? Typeface.BOLD : Typeface.NORMAL);
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        if (requestCode != REQ_PICK || resultCode != RESULT_OK || data == null) {
            return;
        }
        Uri uri = data.getData();
        if (uri == null) {
            return;
        }
        String name = null;
        long size = -1;
        try (Cursor c = getContentResolver().query(uri, null, null, null, null)) {
            if (c != null && c.moveToFirst()) {
                int ni = c.getColumnIndex(OpenableColumns.DISPLAY_NAME);
                int si = c.getColumnIndex(OpenableColumns.SIZE);
                if (ni >= 0 && !c.isNull(ni)) {
                    name = c.getString(ni);
                }
                if (si >= 0 && !c.isNull(si)) {
                    size = c.getLong(si);
                }
            }
        } catch (Exception ignored) {
        }
        pickedUri = uri;
        pickedName = name != null ? name : "file";
        pickedSize = size;
        fileInfo.setText(pickedName + (size >= 0 ? "   " + fmtSize(size) : ""));
        fileInfo.setVisibility(View.VISIBLE);
        resultCard.setVisibility(View.GONE);
        btnUpload.setEnabled(true);
        btnUpload.setAlpha(1f);
    }

    private void startUpload() {
        if (uploading || pickedUri == null) {
            return;
        }
        uploading = true;
        final String server = getServer();
        final String token = getToken();
        final int expires = EXP_VALS[expIdx];
        final int maxDl = DL_VALS[dlIdx];
        final String pwd = etPwd.getText().toString().trim();
        final Uri uri = pickedUri;
        final String name = pickedName;
        final long size = pickedSize;

        btnUpload.setEnabled(false);
        btnUpload.setAlpha(0.55f);
        btnUpload.setText("上传中…");
        resultCard.setVisibility(View.GONE);
        prog.setVisibility(View.VISIBLE);
        prog.setProgress(0);
        progTxt.setVisibility(View.VISIBLE);
        progTxt.setText(size >= 0 ? "准备上传…  0%" : "准备上传…");

        pool.execute(() -> {
            try {
                JSONObject r = Api.upload(this, server, token, uri, name, size, expires, maxDl, pwd,
                        (sent, total) -> ui.post(() -> {
                            if (total > 0) {
                                int pct = (int) (sent * 100 / total);
                                prog.setProgress(pct);
                                progTxt.setText("上传中… " + pct + "%  (" + fmtSize(sent) + " / " + fmtSize(total) + ")");
                            } else {
                                progTxt.setText("上传中… 已发送 " + fmtSize(sent));
                            }
                        }));
                ui.post(() -> onUploadOk(r));
            } catch (Exception e) {
                ui.post(() -> onUploadFail(e.getMessage() == null ? "未知错误" : e.getMessage()));
            }
        });
    }

    private void onUploadOk(JSONObject r) {
        uploading = false;
        btnUpload.setText("上传并生成链接");
        btnUpload.setEnabled(false);
        btnUpload.setAlpha(0.55f);
        prog.setVisibility(View.GONE);
        progTxt.setVisibility(View.GONE);

        lastUrl = r.optString("url", "");
        String nm = r.optString("name", pickedName);
        long sz = r.optLong("size", pickedSize);
        int md = r.optInt("max_downloads", 1);
        String mdText = md == 0 ? "下载次数不限" : "可下载 " + md + " 次";
        resName.setText(nm + "   ·   " + fmtSize(sz) + "   ·   " + mdText);
        resLink.setText(lastUrl);
        resultCard.setVisibility(View.VISIBLE);

        pickedUri = null;
        pickedName = "";
        pickedSize = -1;
        fileInfo.setVisibility(View.GONE);
        etPwd.setText("");
    }

    private void onUploadFail(String msg) {
        uploading = false;
        btnUpload.setText("上传并生成链接");
        btnUpload.setEnabled(pickedUri != null);
        btnUpload.setAlpha(pickedUri != null ? 1f : 0.55f);
        prog.setVisibility(View.GONE);
        progTxt.setVisibility(View.GONE);
        toast("上传失败：" + msg);
    }

    private void copyLink() {
        if (lastUrl.isEmpty()) {
            return;
        }
        ClipboardManager cm = (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
        if (cm != null) {
            cm.setPrimaryClip(ClipData.newPlainText("link", lastUrl));
            toast("链接已复制");
        }
    }

    private void shareLink() {
        if (lastUrl.isEmpty()) {
            return;
        }
        Intent i = new Intent(Intent.ACTION_SEND);
        i.setType("text/plain");
        i.putExtra(Intent.EXTRA_TEXT, lastUrl);
        startActivity(Intent.createChooser(i, "分享链接"));
    }

    private void openLink() {
        if (lastUrl.isEmpty()) {
            return;
        }
        try {
            startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(lastUrl)));
        } catch (Exception e) {
            toast("没有可用的浏览器");
        }
    }

    // ---------------- 管理页 ----------------

    private void setupManage() {
        mSummary = (TextView) findViewById(R.id.mSummary);
        mEmpty = (TextView) findViewById(R.id.mEmpty);
        mList = (LinearLayout) findViewById(R.id.mList);
        findViewById(R.id.btnRefresh).setOnClickListener(v -> loadManage());
    }

    private void loadManage() {
        if (manageLoading) {
            return;
        }
        manageLoading = true;
        mEmpty.setText("加载中…");
        mEmpty.setVisibility(View.VISIBLE);
        final String server = getServer();
        final String token = getToken();
        pool.execute(() -> {
            try {
                final JSONArray arr = Api.list(server, token);
                ui.post(() -> {
                    manageLoading = false;
                    renderManage(arr);
                });
            } catch (Exception e) {
                ui.post(() -> {
                    manageLoading = false;
                    mList.removeAllViews();
                    mSummary.setText("加载失败");
                    mEmpty.setText(e.getMessage() == null ? "网络异常" : e.getMessage());
                    mEmpty.setVisibility(View.VISIBLE);
                });
            }
        });
    }

    private void renderManage(JSONArray arr) {
        mList.removeAllViews();
        mSummary.setText("共 " + arr.length() + " 个文件");
        if (arr.length() == 0) {
            mEmpty.setText("暂无文件，去「上传」页传一个吧");
            mEmpty.setVisibility(View.VISIBLE);
            return;
        }
        mEmpty.setVisibility(View.GONE);
        long now = System.currentTimeMillis() / 1000;
        for (int i = 0; i < arr.length(); i++) {
            JSONObject o = arr.optJSONObject(i);
            if (o == null) {
                continue;
            }
            final String id = o.optString("id");
            final String name = o.optString("name");
            final String url = o.optString("url");
            long size = o.optLong("size");
            long expires = o.optLong("expires_at");
            long created = o.optLong("created_at");
            boolean hasRem = !o.isNull("remaining");
            int remaining = o.optInt("remaining");
            int downloads = o.optInt("downloads", 0);

            LinearLayout row = new LinearLayout(this);
            row.setOrientation(LinearLayout.VERTICAL);
            GradientDrawable bg = new GradientDrawable();
            bg.setCornerRadius(dp(14));
            bg.setColor(0xFFFFFFFF);
            bg.setStroke(dp(1), 0xFFE2E8F0);
            row.setBackground(bg);
            row.setPadding(dp(14), dp(14), dp(14), dp(14));
            LinearLayout.LayoutParams rlp = new LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
            rlp.bottomMargin = dp(10);
            row.setLayoutParams(rlp);

            TextView tvName = new TextView(this);
            tvName.setText(name);
            tvName.setTextSize(15);
            tvName.setTextColor(COLOR_TEXT);
            tvName.setTypeface(null, Typeface.BOLD);
            row.addView(tvName);

            String meta = fmtSize(size)
                    + " · " + (hasRem ? "剩余 " + remaining + " 次" : "不限次数")
                    + "（已下 " + downloads + " 次） · " + fmtLeft(expires - now) + "后过期";
            TextView tvMeta = new TextView(this);
            tvMeta.setText(meta);
            tvMeta.setTextSize(12);
            tvMeta.setTextColor(COLOR_MUTED);
            LinearLayout.LayoutParams mlp = new LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
            mlp.topMargin = dp(4);
            row.addView(tvMeta, mlp);

            TextView tvTime = new TextView(this);
            tvTime.setText("上传于 " + fmtTime(created));
            tvTime.setTextSize(11.5f);
            tvTime.setTextColor(0xFF94A3B8);
            LinearLayout.LayoutParams tlp = new LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
            tlp.topMargin = dp(2);
            row.addView(tvTime, tlp);

            LinearLayout btnRow = new LinearLayout(this);
            btnRow.setOrientation(LinearLayout.HORIZONTAL);
            LinearLayout.LayoutParams brlp = new LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
            brlp.topMargin = dp(12);
            row.addView(btnRow, brlp);

            Button bCopy = smallBtn("复制链接", R.drawable.btn_ghost, 0xFF334155);
            LinearLayout.LayoutParams lp1 = new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f);
            btnRow.addView(bCopy, lp1);
            Button bDel = smallBtn("删除", R.drawable.btn_danger, 0xFFDC2626);
            LinearLayout.LayoutParams lp2 = new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f);
            lp2.leftMargin = dp(8);
            btnRow.addView(bDel, lp2);

            final String server = getServer();
            final String token = getToken();
            bCopy.setOnClickListener(v -> {
                ClipboardManager cm = (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
                if (cm != null) {
                    cm.setPrimaryClip(ClipData.newPlainText("link", url));
                    toast("链接已复制");
                }
            });
            bDel.setOnClickListener(v -> confirmDelete(server, token, id, name));

            mList.addView(row);
        }
    }

    private void confirmDelete(String server, String token, String id, String name) {
        new AlertDialog.Builder(this)
                .setTitle("删除文件")
                .setMessage("确定删除「" + name + "」？删除后链接立即失效。")
                .setNegativeButton("取消", null)
                .setPositiveButton("删除", (d, w) -> pool.execute(() -> {
                    try {
                        Api.delete(server, token, id);
                        ui.post(() -> {
                            toast("已删除");
                            loadManage();
                        });
                    } catch (Exception e) {
                        ui.post(() -> toast("删除失败：" + (e.getMessage() == null ? "网络异常" : e.getMessage())));
                    }
                }))
                .show();
    }

    private Button smallBtn(String text, int bgRes, int color) {
        Button b = new Button(this);
        b.setText(text);
        b.setAllCaps(false);
        b.setTextSize(12.5f);
        b.setTextColor(color);
        b.setBackgroundResource(bgRes);
        b.setPadding(dp(6), dp(9), dp(6), dp(9));
        b.setMinHeight(0);
        b.setMinWidth(0);
        b.setMinimumHeight(0);
        b.setMinimumWidth(0);
        b.setStateListAnimator(null);
        return b;
    }

    // ---------------- 设置页 ----------------

    private void setupSettings() {
        edServer = (EditText) findViewById(R.id.edServer);
        edToken = (EditText) findViewById(R.id.edToken);
        findViewById(R.id.btnSave).setOnClickListener(v -> saveSettings());
    }

    private void fillSettings() {
        edServer.setText(getServer());
        edToken.setText(getToken());
    }

    private void saveSettings() {
        String s = edServer.getText().toString().trim();
        while (s.endsWith("/")) {
            s = s.substring(0, s.length() - 1);
        }
        String t = edToken.getText().toString().trim();
        if (!s.startsWith("http://") && !s.startsWith("https://")) {
            toast("服务器地址需以 http:// 或 https:// 开头");
            return;
        }
        if (t.isEmpty()) {
            toast("上传令牌不能为空");
            return;
        }
        prefs.edit().putString("server", s).putString("token", t).apply();
        edServer.setText(s);
        toast("设置已保存");
    }

    private String getServer() {
        String s = prefs.getString("server", DEFAULT_SERVER).trim();
        while (s.endsWith("/")) {
            s = s.substring(0, s.length() - 1);
        }
        return s;
    }

    private String getToken() {
        return prefs.getString("token", DEFAULT_TOKEN).trim();
    }

    // ---------------- 工具 ----------------

    private void toast(String msg) {
        Toast.makeText(this, msg, Toast.LENGTH_LONG).show();
    }

    private int dp(int v) {
        return Math.round(v * getResources().getDisplayMetrics().density);
    }

    static String fmtSize(long n) {
        if (n < 0) {
            return "未知大小";
        }
        if (n < 1024) {
            return n + " B";
        }
        if (n < 1048576) {
            return String.format(Locale.US, "%.1f KB", n / 1024.0);
        }
        if (n < 1073741824L) {
            return String.format(Locale.US, "%.1f MB", n / 1048576.0);
        }
        return String.format(Locale.US, "%.2f GB", n / 1073741824.0);
    }

    static String fmtLeft(long sec) {
        if (sec <= 0) {
            return "已过期";
        }
        if (sec < 60) {
            return sec + " 秒";
        }
        if (sec < 3600) {
            return (sec / 60) + " 分钟";
        }
        if (sec < 86400) {
            return (sec / 3600) + " 小时";
        }
        return (sec / 86400) + " 天";
    }

    static String fmtTime(long tsSec) {
        return new SimpleDateFormat("yyyy-MM-dd HH:mm", Locale.getDefault()).format(new Date(tsSec * 1000));
    }
}
