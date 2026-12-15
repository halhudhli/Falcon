package com.halhudhli.falcon;

import android.app.AlertDialog;
import android.content.Context;
import android.net.nsd.NsdManager;
import android.net.nsd.NsdServiceInfo;
import android.os.Handler;
import android.os.Looper;
import android.util.Log;
import android.widget.Toast;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.ByteArrayOutputStream;
import java.io.DataInputStream;
import java.io.OutputStream;
import java.net.InetAddress;
import java.nio.charset.StandardCharsets;
import java.security.SecureRandom;
import java.security.cert.X509Certificate;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.atomic.AtomicInteger;

import javax.net.ssl.SSLContext;
import javax.net.ssl.SSLSocket;
import javax.net.ssl.TrustManager;
import javax.net.ssl.X509TrustManager;

/**
 * Chromecast default-receiver client, no SDK and no keys: mDNS discovery
 * (_googlecast._tcp) plus the Cast V2 protocol (TLS + length-framed
 * CastMessage protobuf, hand-encoded) launching the default media receiver
 * CC1AD845 and LOADing the current stream URL.
 */
public final class CastClient {
    private static final String TAG = "FalconCast";
    private static final String NS_CONNECTION = "urn:x-cast:com.google.cast.tp.connection";
    private static final String NS_HEARTBEAT = "urn:x-cast:com.google.cast.tp.heartbeat";
    private static final String NS_RECEIVER = "urn:x-cast:com.google.cast.receiver";
    private static final String NS_MEDIA = "urn:x-cast:com.google.cast.media";
    private static final String DEFAULT_RECEIVER = "CC1AD845";

    private CastClient() {}

    private static final class Device {
        String name;
        InetAddress host;
        int port;
    }

    /** Discover Chromecasts for a few seconds, let the user pick, then cast.
     *  Everything UI/NSD runs on the main looper, whoever called us. */
    public static void pickAndCast(Context ctx, String url, String title) {
        if (Looper.myLooper() != Looper.getMainLooper()) {
            new Handler(Looper.getMainLooper()).post(() -> pickAndCast(ctx, url, title));
            return;
        }
        String lower = url == null ? "" : url.toLowerCase(java.util.Locale.US);
        String path = lower.split("\\?")[0];
        if (path.endsWith(".mkv") || path.endsWith(".avi")) {
            Toast.makeText(ctx,
                    "صيغة MKV/AVI لا يدعمها مستقبِل Chromecast الافتراضي — يُختار مصدر MP4 أو HLS",
                    Toast.LENGTH_LONG).show();
            return;
        }
        if (url == null || url.isEmpty() || url.startsWith("file://")) {
            Toast.makeText(ctx, "البث إلى Chromecast يحتاج مصدرًا عبر الشبكة",
                    Toast.LENGTH_LONG).show();
            return;
        }
        Toast.makeText(ctx, "يُبحث عن أجهزة Chromecast…", Toast.LENGTH_SHORT).show();
        NsdManager nsd = (NsdManager) ctx.getSystemService(Context.NSD_SERVICE);
        List<Device> devices = new ArrayList<>();
        Handler main = new Handler(Looper.getMainLooper());
        NsdManager.DiscoveryListener listener = new NsdManager.DiscoveryListener() {
            @Override public void onDiscoveryStarted(String type) {}
            @Override public void onDiscoveryStopped(String type) {}
            @Override public void onStartDiscoveryFailed(String type, int code) {
                Log.w(TAG, "discovery start failed " + code);
            }
            @Override public void onStopDiscoveryFailed(String type, int code) {}
            @Override public void onServiceLost(NsdServiceInfo info) {}
            @Override public void onServiceFound(NsdServiceInfo info) {
                nsd.resolveService(info, new NsdManager.ResolveListener() {
                    @Override public void onResolveFailed(NsdServiceInfo i, int code) {}
                    @Override public void onServiceResolved(NsdServiceInfo i) {
                        Device d = new Device();
                        d.name = i.getServiceName();
                        d.host = i.getHost();
                        d.port = i.getPort();
                        synchronized (devices) {
                            for (Device e : devices) {
                                if (e.host.equals(d.host) && e.port == d.port) return;
                            }
                            devices.add(d);
                        }
                        Log.i(TAG, "cast device " + d.name + " " + d.host + ":" + d.port);
                    }
                });
            }
        };
        try {
            nsd.discoverServices("_googlecast._tcp", NsdManager.PROTOCOL_DNS_SD, listener);
        } catch (Throwable t) {
            Log.e(TAG, "discovery failed", t);
            Toast.makeText(ctx, "تعذر البحث عن أجهزة Chromecast", Toast.LENGTH_LONG).show();
            return;
        }
        main.postDelayed(() -> {
            try { nsd.stopServiceDiscovery(listener); } catch (Throwable ignored) {}
            List<Device> found;
            synchronized (devices) { found = new ArrayList<>(devices); }
            if (found.isEmpty()) {
                Toast.makeText(ctx,
                        "لا أجهزة Chromecast على الشبكة نفسها — يُتحقق من الواي فاي",
                        Toast.LENGTH_LONG).show();
                return;
            }
            String[] names = new String[found.size()];
            for (int i = 0; i < found.size(); i++) names[i] = found.get(i).name;
            new AlertDialog.Builder(ctx)
                    .setTitle("البث إلى Chromecast")
                    .setItems(names, (dialog, which) ->
                            castTo(ctx, found.get(which), url, title))
                    .setNegativeButton("إلغاء", null)
                    .show();
        }, 4000);
    }

    private static void castTo(Context ctx, Device device, String url, String title) {
        Toast.makeText(ctx, "يُتصل بـ " + device.name + "…", Toast.LENGTH_SHORT).show();
        new Thread(() -> {
            try {
                Session session = new Session(device);
                session.connectAndLoad(url, title);
                toast(ctx, "يُبث الآن إلى " + device.name);
            } catch (Throwable t) {
                Log.e(TAG, "cast failed", t);
                toast(ctx, "تعذر البث إلى Chromecast — يُجرَّب مصدر آخر");
            }
        }, "falcon-cast").start();
    }

    private static void toast(Context ctx, String msg) {
        new Handler(Looper.getMainLooper()).post(() ->
                Toast.makeText(ctx, msg, Toast.LENGTH_LONG).show());
    }

    /** One Cast V2 session: CONNECT, LAUNCH default receiver, LOAD media. */
    private static final class Session {
        private final Device device;
        private final AtomicInteger requestId = new AtomicInteger(1);
        private SSLSocket socket;
        private OutputStream out;
        private DataInputStream in;
        private volatile boolean open;

        Session(Device device) { this.device = device; }

        void connectAndLoad(String url, String title) throws Exception {
            TrustManager[] trustAll = new TrustManager[]{new X509TrustManager() {
                @Override public void checkClientTrusted(X509Certificate[] c, String a) {}
                @Override public void checkServerTrusted(X509Certificate[] c, String a) {}
                @Override public X509Certificate[] getAcceptedIssuers() {
                    return new X509Certificate[0];
                }
            }};
            SSLContext ssl = SSLContext.getInstance("TLS");
            ssl.init(null, trustAll, new SecureRandom());
            socket = (SSLSocket) ssl.getSocketFactory()
                    .createSocket(device.host, device.port);
            socket.setSoTimeout(15000);
            socket.startHandshake();
            out = socket.getOutputStream();
            in = new DataInputStream(socket.getInputStream());
            open = true;
            Log.i(TAG, "cast TLS connected " + device.name);

            send("receiver-0", NS_CONNECTION,
                    new JSONObject().put("type", "CONNECT"));
            send("receiver-0", NS_RECEIVER, new JSONObject()
                    .put("type", "LAUNCH")
                    .put("appId", DEFAULT_RECEIVER)
                    .put("requestId", requestId.getAndIncrement()));

            String transportId = null;
            String sessionId = null;
            long deadline = System.currentTimeMillis() + 20000;
            while (System.currentTimeMillis() < deadline
                    && (transportId == null || sessionId == null)) {
                Message msg = receive();
                if (msg == null) break;
                if (NS_HEARTBEAT.equals(msg.namespace)) {
                    send(msg.source, NS_HEARTBEAT,
                            new JSONObject().put("type", "PONG"));
                    continue;
                }
                JSONObject payload = new JSONObject(msg.payload);
                if ("RECEIVER_STATUS".equals(payload.optString("type"))) {
                    JSONArray apps = payload.optJSONObject("status") == null
                            ? null
                            : payload.optJSONObject("status").optJSONArray("applications");
                    if (apps != null) {
                        for (int i = 0; i < apps.length(); i++) {
                            JSONObject app = apps.getJSONObject(i);
                            if (DEFAULT_RECEIVER.equals(app.optString("appId"))) {
                                transportId = app.optString("transportId", null);
                                sessionId = app.optString("sessionId", null);
                                break;
                            }
                        }
                    }
                }
            }
            if (transportId == null || sessionId == null) {
                throw new IllegalStateException("default receiver did not start");
            }
            Log.i(TAG, "cast receiver ready transport=" + transportId);

            send(transportId, NS_CONNECTION,
                    new JSONObject().put("type", "CONNECT"));
            JSONObject metadata = new JSONObject()
                    .put("metadataType", 0)
                    .put("title", title == null ? "Falcon" : title);
            JSONObject media = new JSONObject()
                    .put("contentId", url)
                    .put("contentType", contentType(url))
                    .put("streamType", "BUFFERED")
                    .put("metadata", metadata);
            send(transportId, NS_MEDIA, new JSONObject()
                    .put("type", "LOAD")
                    .put("requestId", requestId.getAndIncrement())
                    .put("sessionId", sessionId)
                    .put("media", media)
                    .put("autoplay", true)
                    .put("currentTime", 0));

            // Success only on a real playerState; LOAD_FAILED is a failure,
            // and silence is a failure too — never claim casting blindly.
            long until = System.currentTimeMillis() + 20000;
            socket.setSoTimeout(3000);
            boolean playing = false;
            while (System.currentTimeMillis() < until && !playing) {
                Message msg;
                try {
                    msg = receive();
                } catch (java.net.SocketTimeoutException ignored) {
                    continue;
                }
                if (msg == null) continue;
                if (NS_HEARTBEAT.equals(msg.namespace)) {
                    send(msg.source, NS_HEARTBEAT,
                            new JSONObject().put("type", "PONG"));
                    continue;
                }
                if (!NS_MEDIA.equals(msg.namespace)) continue;
                JSONObject payload = new JSONObject(msg.payload);
                String type = payload.optString("type");
                if ("LOAD_FAILED".equals(type) || "LOAD_CANCELLED".equals(type)
                        || "INVALID_REQUEST".equals(type)) {
                    open = false;
                    socket.close();
                    throw new IllegalStateException("receiver rejected LOAD: " + type);
                }
                if ("MEDIA_STATUS".equals(type)) {
                    JSONArray status = payload.optJSONArray("status");
                    if (status != null) {
                        for (int i = 0; i < status.length(); i++) {
                            String state = status.getJSONObject(i)
                                    .optString("playerState");
                            Log.i(TAG, "cast playerState=" + state);
                            if ("PLAYING".equals(state) || "BUFFERING".equals(state)) {
                                playing = true;
                            } else if ("IDLE".equals(state)) {
                                String idle = status.getJSONObject(i)
                                        .optString("idleReason");
                                if ("ERROR".equals(idle)) {
                                    open = false;
                                    socket.close();
                                    throw new IllegalStateException(
                                            "receiver playback error");
                                }
                            }
                        }
                    }
                }
            }
            open = false;
            socket.close();
            if (!playing) {
                throw new IllegalStateException(
                        "receiver never reported PLAYING/BUFFERING");
            }
        }

        private static String contentType(String url) {
            String u = url.toLowerCase(java.util.Locale.US);
            if (u.contains(".m3u8")) return "application/x-mpegURL";
            if (u.contains(".mpd")) return "application/dash+xml";
            if (u.contains(".webm")) return "video/webm";
            if (u.contains(".mp3")) return "audio/mpeg";
            if (u.contains(".m4a") || u.contains(".aac")) return "audio/mp4";
            return "video/mp4";
        }

        private synchronized void send(String destination, String namespace,
                                       JSONObject payload) throws Exception {
            byte[] body = encodeMessage(destination, namespace, payload.toString());
            out.write(new byte[]{
                    (byte) (body.length >>> 24), (byte) (body.length >>> 16),
                    (byte) (body.length >>> 8), (byte) body.length});
            out.write(body);
            out.flush();
        }

        private Message receive() throws Exception {
            int len = in.readInt();
            if (len <= 0 || len > 1_000_000) return null;
            byte[] body = new byte[len];
            in.readFully(body);
            return decodeMessage(body);
        }
    }

    private static final class Message {
        String source = "";
        String namespace = "";
        String payload = "";
    }

    // ---- CastMessage protobuf, hand-encoded (no protobuf dependency) ----
    // fields: 1 protocol_version varint, 2 source_id, 3 destination_id,
    // 4 namespace, 5 payload_type varint, 6 payload_utf8

    private static byte[] encodeMessage(String destination, String namespace,
                                        String payload) throws Exception {
        ByteArrayOutputStream buf = new ByteArrayOutputStream();
        writeVarintField(buf, 1, 0);
        writeStringField(buf, 2, "sender-0");
        writeStringField(buf, 3, destination);
        writeStringField(buf, 4, namespace);
        writeVarintField(buf, 5, 0);
        writeStringField(buf, 6, payload);
        return buf.toByteArray();
    }

    private static void writeVarintField(ByteArrayOutputStream buf, int field, long value) {
        writeVarint(buf, (long) field << 3);
        writeVarint(buf, value);
    }

    private static void writeStringField(ByteArrayOutputStream buf, int field, String value) {
        byte[] bytes = value.getBytes(StandardCharsets.UTF_8);
        writeVarint(buf, ((long) field << 3) | 2);
        writeVarint(buf, bytes.length);
        buf.write(bytes, 0, bytes.length);
    }

    private static void writeVarint(ByteArrayOutputStream buf, long value) {
        long v = value;
        while (true) {
            if ((v & ~0x7FL) == 0) {
                buf.write((int) v);
                return;
            }
            buf.write((int) ((v & 0x7F) | 0x80));
            v >>>= 7;
        }
    }

    private static Message decodeMessage(byte[] body) {
        Message msg = new Message();
        int[] pos = {0};
        while (pos[0] < body.length) {
            long tag = readVarint(body, pos);
            int field = (int) (tag >>> 3);
            int wire = (int) (tag & 7);
            if (wire == 0) {
                readVarint(body, pos);
            } else if (wire == 2) {
                int len = (int) readVarint(body, pos);
                String value = new String(body, pos[0], len, StandardCharsets.UTF_8);
                pos[0] += len;
                if (field == 2) msg.source = value;
                else if (field == 4) msg.namespace = value;
                else if (field == 6) msg.payload = value;
            } else {
                break;
            }
        }
        return msg;
    }

    private static long readVarint(byte[] body, int[] pos) {
        long result = 0;
        int shift = 0;
        while (pos[0] < body.length) {
            int b = body[pos[0]++] & 0xFF;
            result |= (long) (b & 0x7F) << shift;
            if ((b & 0x80) == 0) break;
            shift += 7;
        }
        return result;
    }
}
