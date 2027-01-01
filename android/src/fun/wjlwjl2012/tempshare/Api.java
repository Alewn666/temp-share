package fun.wjlwjl2012.tempshare;

import android.content.ContentResolver;
import android.content.Context;
import android.net.Uri;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.util.UUID;

/** 与临时分享服务端通信（仅用标准库，无第三方依赖）。 */
final class Api {

    interface Progress {
        void onProgress(long sent, long total);
    }

    private Api() {
    }

    /** 上传文件（multipart），返回服务端 JSON：{id,name,size,expires_at,max_downloads,url,download_url} */
    static JSONObject upload(Context ctx, String base, String token, Uri uri, String name, long size,
                             int expires, int maxDownloads, String password, Progress cb) throws IOException {
        String url = join(base, "/api/upload");
        String boundary = "----TempShare" + UUID.randomUUID().toString().replace("-", "");
        StringBuilder sb = new StringBuilder();
        field(sb, boundary, "expires", String.valueOf(expires));
        field(sb, boundary, "max_downloads", String.valueOf(maxDownloads));
        if (password != null && !password.isEmpty()) {
            field(sb, boundary, "password", password);
        }
        String fileName = (name == null || name.isEmpty()) ? "file" : name;
        sb.append("--").append(boundary).append("\r\n");
        sb.append("Content-Disposition: form-data; name=\"file\"; filename=\"")
                .append(quoteEsc(fileName)).append("\"\r\n");
        sb.append("Content-Type: application/octet-stream\r\n\r\n");
        byte[] head = sb.toString().getBytes(StandardCharsets.UTF_8);
        byte[] tail = ("\r\n--" + boundary + "--\r\n").getBytes(StandardCharsets.UTF_8);
        long total = size >= 0 ? (long) head.length + size + tail.length : -1;

        HttpURLConnection conn = (HttpURLConnection) new URL(url).openConnection();
        conn.setConnectTimeout(20000);
        conn.setReadTimeout(300000);
        conn.setRequestMethod("POST");
        conn.setDoOutput(true);
        conn.setRequestProperty("Content-Type", "multipart/form-data; boundary=" + boundary);
        conn.setRequestProperty("X-Upload-Token", token);
        if (total >= 0) {
            conn.setFixedLengthStreamingMode(total);
        } else {
            conn.setChunkedStreamingMode(65536);
        }
        conn.connect();
        try (OutputStream out = conn.getOutputStream()) {
            out.write(head);
            ContentResolver cr = ctx.getContentResolver();
            long sent = 0;
            try (InputStream in = cr.openInputStream(uri)) {
                if (in == null) {
                    throw new IOException("读不到这个文件");
                }
                byte[] buf = new byte[65536];
                int n;
                while ((n = in.read(buf)) > 0) {
                    out.write(buf, 0, n);
                    sent += n;
                    if (cb != null) {
                        cb.onProgress(sent, size);
                    }
                }
            }
            out.write(tail);
            out.flush();
        }
        int code = conn.getResponseCode();
        String body = readBody(code >= 400 ? conn.getErrorStream() : conn.getInputStream());
        conn.disconnect();
        if (code != 200) {
            throw err(code, body);
        }
        try {
            return new JSONObject(body);
        } catch (JSONException e) {
            throw new IOException("服务器返回格式不对");
        }
    }

    /** 管理端文件列表（需上传令牌） */
    static JSONArray list(String base, String token) throws IOException {
        HttpURLConnection conn = open(join(base, "/api/list"), "GET", token);
        int code = conn.getResponseCode();
        String body = readBody(code >= 400 ? conn.getErrorStream() : conn.getInputStream());
        conn.disconnect();
        if (code != 200) {
            throw err(code, body);
        }
        try {
            return new JSONObject(body).getJSONArray("files");
        } catch (JSONException e) {
            throw new IOException("服务器返回格式不对");
        }
    }

    /** 删除文件（需上传令牌） */
    static void delete(String base, String token, String id) throws IOException {
        HttpURLConnection conn = open(join(base, "/api/file/" + Uri.encode(id)), "DELETE", token);
        int code = conn.getResponseCode();
        String body = readBody(code >= 400 ? conn.getErrorStream() : conn.getInputStream());
        conn.disconnect();
        if (code != 200) {
            throw err(code, body);
        }
    }

    private static HttpURLConnection open(String url, String method, String token) throws IOException {
        HttpURLConnection conn = (HttpURLConnection) new URL(url).openConnection();
        conn.setConnectTimeout(20000);
        conn.setReadTimeout(60000);
        conn.setRequestMethod(method);
        conn.setRequestProperty("X-Upload-Token", token);
        return conn;
    }

    private static void field(StringBuilder sb, String boundary, String name, String value) {
        sb.append("--").append(boundary).append("\r\n");
        sb.append("Content-Disposition: form-data; name=\"").append(name).append("\"\r\n\r\n");
        sb.append(value).append("\r\n");
    }

    private static String quoteEsc(String s) {
        return s.replace("\\", "\\\\").replace("\"", "\\\"")
                .replace("\r", " ").replace("\n", " ");
    }

    private static String join(String base, String path) {
        String b = base == null ? "" : base.trim();
        while (b.endsWith("/")) {
            b = b.substring(0, b.length() - 1);
        }
        return b + path;
    }

    private static String readBody(InputStream in) throws IOException {
        if (in == null) {
            return "";
        }
        try (InputStream is = in) {
            ByteArrayOutputStream bo = new ByteArrayOutputStream();
            byte[] buf = new byte[4096];
            int n;
            while ((n = is.read(buf)) > 0) {
                bo.write(buf, 0, n);
            }
            return new String(bo.toByteArray(), StandardCharsets.UTF_8);
        }
    }

    private static IOException err(int code, String body) {
        String msg = "HTTP " + code;
        try {
            JSONObject o = new JSONObject(body);
            if (o.has("error")) {
                msg = o.optString("error", msg);
            }
        } catch (Exception ignored) {
        }
        return new IOException(msg);
    }
}
