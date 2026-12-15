package com.halhudhli.falcon;

import android.app.Activity;
import android.content.Context;
import android.graphics.Color;
import android.media.MediaPlayer;
import android.net.Uri;
import android.os.Bundle;
import android.util.AttributeSet;
import android.util.Log;
import android.view.Gravity;
import android.view.View;
import android.view.WindowManager;
import android.widget.Button;
import android.widget.FrameLayout;
import android.widget.MediaController;
import android.widget.TextView;
import android.widget.Toast;
import android.widget.VideoView;

import java.io.File;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.util.Locale;

import is.xyz.mpv.BaseMPVView;
import is.xyz.mpv.MPV;
import is.xyz.mpv.MPVNode;

/** Thin playback shell. Video plays through libmpv (mpv-android-lib) on a
 *  SurfaceView with vo=mediacodec_embed + hwdec=mediacodec by default:
 *  the vo=gpu + hwdec=mediacodec-copy path leaked sync_file fds and
 *  crashed the app on the owner's HONOR MagicPad 3 (Android 17), so it
 *  survives only behind the boolean intent extra "legacy_vo". If libmpv
 *  fails to start or the stream never produces frames, it falls back
 *  once to the platform VideoView. Audio keeps the platform
 *  MediaPlayer. Rust owns the rest. */
public class PlayerActivity extends Activity {
    private static final String TAG = "FalconPlayer";
    private static PlayerActivity instance;
    private VideoView video;
    private MediaPlayer audio;
    private TextView status;
    private FrameLayout root;
    private FalconMpvView mpvView;
    private volatile boolean mpvAlive;
    private volatile boolean fellBack;
    private volatile boolean userStopped;
    private volatile boolean userPaused;
    private boolean wasPlayingBeforePause;
    private double startSecs;
    private String url = "";
    private double[][] segments = new double[0][];
    private String title = "Falcon";
    private String headers = "";
    private String subtitles = "";
    private boolean legacyVo;

    /** SurfaceView backed by libmpv; options set before native init.
     *  BaseMPVView is a SurfaceView whose holder callbacks call the
     *  library's attachSurface/detachSurface, which set mpv's "wid"
     *  option to the surface's ANativeWindow — exactly what
     *  vo=mediacodec_embed renders into with direct hwdec=mediacodec. */
    public static class FalconMpvView extends BaseMPVView {
        private final boolean legacyVo;

        public FalconMpvView(Context context, AttributeSet attrs, boolean legacyVo) {
            super(context, attrs);
            this.legacyVo = legacyVo;
        }

        @Override
        protected void initOptions() {
            super.initOptions();
            MPV mpv = getMpv();
            if (legacyVo) {
                // Rollback path only ("legacy_vo" intent extra): known
                // sync_file fd leak on the owner's tablet, see class doc.
                mpv.setOptionString("hwdec", "mediacodec-copy");
                mpv.setOptionString("vo", "gpu");
                mpv.setOptionString("gpu-context", "android");
            } else {
                mpv.setOptionString("hwdec", "mediacodec");
                mpv.setOptionString("vo", "mediacodec_embed");
            }
            mpv.setOptionString("tls-verify", "yes");
            mpv.setOptionString("cache", "yes");
            mpv.setOptionString("demuxer-max-bytes", "64MiB");
            mpv.setOptionString("sub-auto", "fuzzy");
            mpv.setOptionString("slang", "ar,ara,arabic,en,eng");
            mpv.setOptionString("alang", "ar,ara,arabic,en,eng");
        }
    }

    public static boolean hasInstance() {
        return instance != null && !instance.isFinishing();
    }

    /** Strip URLs (stream links carry tokens) from mpv log lines. */
    static String sanitizeLog(String text) {
        if (text == null) return "";
        return text.replaceAll("https?://\\S+", "[url]")
                   .replaceAll("(?i)(authorization|cookie|referer)\\s*[:=]\\s*\\S+", "$1=[redacted]");
    }

    private java.util.Map<String, String> headerMap() {
        java.util.Map<String, String> map = new java.util.HashMap<>();
        if (headers != null) {
            for (String line : headers.split("\n")) {
                int colon = line.indexOf(':');
                if (colon > 0) {
                    map.put(line.substring(0, colon).trim(),
                            line.substring(colon + 1).trim());
                }
            }
        }
        return map;
    }

    public static void pausePlayback() {
        if (instance == null) return;
        instance.userPaused = true;
        instance.runOnUiThread(() -> {
            if (instance.mpvAlive && instance.mpvView != null) {
                instance.mpvView.getMpv().setPropertyBoolean("pause", true);
            }
            if (instance.video != null && instance.video.isPlaying()) instance.video.pause();
            if (instance.audio != null && instance.audio.isPlaying()) instance.audio.pause();
        });
    }

    public static void resumePlayback() {
        if (instance == null) return;
        instance.userPaused = false;
        instance.runOnUiThread(() -> {
            if (instance.mpvAlive && instance.mpvView != null) {
                instance.mpvView.getMpv().setPropertyBoolean("pause", false);
            }
            if (instance.video != null) instance.video.start();
            if (instance.audio != null) instance.audio.start();
        });
    }

    public static void stopPlayback() {
        if (instance == null) return;
        instance.userStopped = true;
        instance.stopFdMonitor();
        instance.runOnUiThread(() -> instance.finish());
    }

    // Open-fd watchdog: the legacy vo=gpu path leaked sync_file fds
    // until the process died, so log the count every 10s during
    // playback to prove (or catch) growth on device. Count only —
    // never fd targets, which could carry stream URLs.
    private android.os.Handler fdHandler;
    private Runnable fdRunnable;

    private void startFdMonitor() {
        if (fdRunnable != null) return;
        fdHandler = new android.os.Handler(android.os.Looper.getMainLooper());
        fdRunnable = new Runnable() {
            @Override
            public void run() {
                String[] fds = new File("/proc/self/fd").list();
                Log.i(TAG, "falcon-fd count=" + (fds == null ? -1 : fds.length));
                if (fdRunnable == this) fdHandler.postDelayed(this, 10000);
            }
        };
        fdHandler.post(fdRunnable);
    }

    private void stopFdMonitor() {
        if (fdHandler != null && fdRunnable != null) {
            fdHandler.removeCallbacks(fdRunnable);
        }
        fdRunnable = null;
        fdHandler = null;
    }

    private static final double[] SPEEDS = {1.0, 1.25, 1.5, 2.0, 0.75};
    private int speedIndex = 0;
    private android.os.Handler sleepHandler;
    private Runnable sleepRunnable;

    private void toast(String msg) {
        Toast.makeText(this, msg, Toast.LENGTH_SHORT).show();
    }

    public static void cycleSubtitle() {
        if (instance == null) return;
        instance.runOnUiThread(() -> {
            if (instance.mpvAlive && instance.mpvView != null) {
                instance.mpvView.getMpv().command(new String[]{"cycle", "sub"});
                instance.toast("بُدّلت الترجمة");
            } else instance.toast("الترجمة متاحة في مشغّل libmpv");
        });
    }

    private int subSizeIndex = 1;
    private int subDelayIndex = 0;
    private boolean subBackground = false;

    public static void cycleSubtitleSize() {
        if (instance == null) return;
        instance.runOnUiThread(() -> {
            double[] sizes = {36, 48, 60, 72};
            instance.subSizeIndex = (instance.subSizeIndex + 1) % sizes.length;
            if (instance.mpvAlive && instance.mpvView != null) {
                instance.mpvView.getMpv().setPropertyDouble("sub-font-size", sizes[instance.subSizeIndex]);
                instance.toast("حجم الترجمة " + (int) sizes[instance.subSizeIndex]);
            } else instance.toast("ضبط الترجمة متاح في مشغّل libmpv");
        });
    }

    public static void cycleSubtitleDelay() {
        if (instance == null) return;
        instance.runOnUiThread(() -> {
            double[] delays = {0, 0.5, 1.0, -0.5, -1.0};
            instance.subDelayIndex = (instance.subDelayIndex + 1) % delays.length;
            if (instance.mpvAlive && instance.mpvView != null) {
                instance.mpvView.getMpv().setPropertyDouble("sub-delay", delays[instance.subDelayIndex]);
                instance.toast("توقيت الترجمة " + delays[instance.subDelayIndex] + " ثانية");
            } else instance.toast("ضبط الترجمة متاح في مشغّل libmpv");
        });
    }

    public static void cycleSubtitleBackground() {
        if (instance == null) return;
        instance.runOnUiThread(() -> {
            instance.subBackground = !instance.subBackground;
            if (instance.mpvAlive && instance.mpvView != null) {
                instance.mpvView.getMpv().setOptionString("sub-back-color",
                        instance.subBackground ? "#AA000000" : "#00000000");
                instance.toast(instance.subBackground ? "خلفية الترجمة مفعّلة" : "خلفية الترجمة معطّلة");
            } else instance.toast("ضبط الترجمة متاح في مشغّل libmpv");
        });
    }

    public static void cycleAudio() {
        if (instance == null) return;
        instance.runOnUiThread(() -> {
            if (instance.mpvAlive && instance.mpvView != null) {
                instance.mpvView.getMpv().command(new String[]{"cycle", "audio"});
                instance.toast("بُدّل المسار الصوتي");
            } else instance.toast("المسارات الصوتية متاحة في مشغّل libmpv");
        });
    }

    public static void cycleSpeed() {
        if (instance == null) return;
        instance.runOnUiThread(() -> {
            instance.speedIndex = (instance.speedIndex + 1) % SPEEDS.length;
            double speed = SPEEDS[instance.speedIndex];
            if (instance.mpvAlive && instance.mpvView != null) {
                instance.mpvView.getMpv().setPropertyDouble("speed", speed);
            }
            if (instance.audio != null && android.os.Build.VERSION.SDK_INT >= 23) {
                try { instance.audio.setPlaybackParams(
                        instance.audio.getPlaybackParams().setSpeed((float) speed)); }
                catch (Throwable ignored) {}
            }
            instance.toast("السرعة " + speed + "×");
        });
    }

    public static void skipIntro() { seekBy(85); }
    public static void seekBack() { seekBy(-10); }
    public static void seekForward() { seekBy(10); }

    private static void seekBy(int seconds) {
        if (instance == null) return;
        instance.runOnUiThread(() -> {
            if (instance.mpvAlive && instance.mpvView != null) {
                instance.mpvView.getMpv().command(new String[]{
                        "seek", String.valueOf(seconds), "relative"});
            } else if (instance.video != null) {
                instance.video.seekTo(Math.max(0,
                        instance.video.getCurrentPosition() + seconds * 1000));
            } else if (instance.audio != null) {
                try { instance.audio.seekTo(Math.max(0,
                        instance.audio.getCurrentPosition() + seconds * 1000)); }
                catch (Throwable ignored) {}
            }
            instance.toast(seconds == 85 ? "تُخطيت المقدمة"
                    : seconds > 0 ? "قُدّم ١٠ ثوانٍ" : "رُجع ١٠ ثوانٍ");
        });
    }

    /** Sleep timer: cycles 45 -> 30 -> 15 -> off, pauses playback. */
    public static void cycleSleepTimer() {
        if (instance == null) return;
        instance.runOnUiThread(() -> {
            if (instance.sleepHandler == null) {
                instance.sleepHandler = new android.os.Handler(
                        android.os.Looper.getMainLooper());
            }
            if (instance.sleepRunnable != null) {
                instance.sleepHandler.removeCallbacks(instance.sleepRunnable);
                instance.sleepRunnable = null;
                instance.toast("أُلغي مؤقّت النوم");
                return;
            }
            instance.sleepRunnable = () -> {
                pausePlayback();
                instance.toast("أُوقف التشغيل بمؤقّت النوم");
                instance.sleepRunnable = null;
            };
            instance.sleepHandler.postDelayed(instance.sleepRunnable, 45 * 60 * 1000L);
            instance.toast("ضُبط مؤقّت النوم على ٤٥ دقيقة — لمسة أخرى تلغيه");
        });
    }

    private Button controlButton(String label, Runnable action) {
        Button b = new Button(this);
        b.setText(label);
        b.setTextColor(Color.rgb(244, 236, 216));
        b.setBackgroundColor(Color.argb(170, 20, 20, 26));
        b.setOnClickListener(v -> action.run());
        return b;
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        instance = this;
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        hideSystemUi();

        url = getIntent().getStringExtra("url");
        String seg = getIntent().getStringExtra("segments");
        if (seg != null && !seg.isEmpty()) {
            java.util.List<double[]> list = new java.util.ArrayList<>();
            for (String part : seg.split(",")) {
                String[] ab = part.split("-");
                try {
                    if (ab.length == 2) list.add(new double[]{
                            Double.parseDouble(ab[0]), Double.parseDouble(ab[1])});
                } catch (NumberFormatException ignored) {}
            }
            segments = list.toArray(new double[0][]);
            Log.i(TAG, "sponsorblock segments=" + segments.length);
        }
        title = getIntent().getStringExtra("title");
        headers = getIntent().getStringExtra("headers");
        subtitles = getIntent().getStringExtra("subtitles");
        if (headers == null) headers = "";
        if (subtitles == null) subtitles = "";
        boolean audioOnly = getIntent().getBooleanExtra("audio", false);
        legacyVo = getIntent().getBooleanExtra("legacy_vo", false);
        startSecs = getIntent().getDoubleExtra("start", 0);
        if (url == null) url = "";
        if (title == null) title = "Falcon";

        root = new FrameLayout(this);
        root.setBackgroundColor(Color.rgb(10, 10, 13));

        status = new TextView(this);
        status.setTextColor(Color.rgb(240, 217, 140));
        status.setTextSize(18);
        status.setGravity(Gravity.CENTER);
        status.setText("يُفتح البث…\n" + title);
        root.addView(status, new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.MATCH_PARENT));
        setContentView(root);

        Button cast = new Button(this);
        cast.setText("بث Chromecast");
        cast.setTextColor(Color.rgb(20, 16, 5));
        cast.setBackgroundColor(Color.rgb(212, 175, 55));
        FrameLayout.LayoutParams castParams = new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.WRAP_CONTENT,
                FrameLayout.LayoutParams.WRAP_CONTENT);
        castParams.gravity = Gravity.TOP | Gravity.START;
        castParams.setMargins(36, 36, 36, 36);
        cast.setLayoutParams(castParams);
        cast.setOnClickListener(v -> CastClient.pickAndCast(this, url, title));
        root.addView(cast);

        android.widget.LinearLayout controls = new android.widget.LinearLayout(this);
        controls.setOrientation(android.widget.LinearLayout.HORIZONTAL);
        controls.setGravity(Gravity.CENTER);
        controls.addView(controlButton("رجوع ١٠", PlayerActivity::seekBack));
        controls.addView(controlButton("تقديم ١٠", PlayerActivity::seekForward));
        controls.addView(controlButton("الترجمة", PlayerActivity::cycleSubtitle));
        controls.addView(controlButton("الصوت", PlayerActivity::cycleAudio));
        controls.addView(controlButton("السرعة", PlayerActivity::cycleSpeed));
        controls.addView(controlButton("حجم الترجمة", PlayerActivity::cycleSubtitleSize));
        controls.addView(controlButton("توقيت الترجمة", PlayerActivity::cycleSubtitleDelay));
        controls.addView(controlButton("خلفية الترجمة", PlayerActivity::cycleSubtitleBackground));
        controls.addView(controlButton("مؤقّت النوم", PlayerActivity::cycleSleepTimer));
        FrameLayout.LayoutParams controlParams = new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.WRAP_CONTENT,
                FrameLayout.LayoutParams.WRAP_CONTENT);
        controlParams.gravity = Gravity.BOTTOM | Gravity.CENTER_HORIZONTAL;
        controlParams.setMargins(24, 24, 24, 36);
        controls.setLayoutParams(controlParams);
        root.addView(controls);

        if (audioOnly) {
            startAudio();
        } else if (!startMpv()) {
            startNativeVideo();
        }
        startFdMonitor();
    }

    private boolean startMpv() {
        try {
            mpvView = new FalconMpvView(this, null, legacyVo);
            root.addView(mpvView, 0, new FrameLayout.LayoutParams(
                    FrameLayout.LayoutParams.MATCH_PARENT,
                    FrameLayout.LayoutParams.MATCH_PARENT));
            File config = new File(getFilesDir(), "mpv");
            File cache = new File(getCacheDir(), "mpv");
            //noinspection ResultOfMethodCallIgnored
            config.mkdirs();
            //noinspection ResultOfMethodCallIgnored
            cache.mkdirs();
            File ca = new File(config, "cacert.pem");
            try (InputStream in = getAssets().open("cacert.pem");
                 FileOutputStream out = new FileOutputStream(ca)) {
                byte[] buf = new byte[8192];
                int n;
                while ((n = in.read(buf)) > 0) out.write(buf, 0, n);
            } catch (Throwable ignored) {
            }
            mpvView.initialize(config.getAbsolutePath(), cache.getAbsolutePath());
            MPV mpv = mpvView.getMpv();
            if (ca.exists()) mpv.setOptionString("tls-ca-file", ca.getAbsolutePath());
            mpv.addLogObserver((prefix, level, text) ->
                    Log.i(TAG, "mpv[" + prefix + "] " + sanitizeLog(text.trim())));
            mpv.addObserver(new MPV.EventObserver() {
                @Override public void eventProperty(String property) {}
                @Override public void eventProperty(String property, long value) {}
                @Override public void eventProperty(String property, boolean value) {}
                @Override public void eventProperty(String property, String value) {}
                @Override public void eventProperty(String property, double value) {}
                @Override public void eventProperty(String property, MPVNode value) {}
                @Override public void event(int eventId, MPVNode data) {
                    // MPV_EVENT_END_FILE = 7; reason 3 = error in the node map
                    if (eventId == 7 && data != null && !userStopped && !userPaused
                            && data.toString().contains("error")) {
                        Log.w(TAG, "mpv end-file error, falling back");
                        runOnUiThread(() -> fallbackToNative("تعذر التشغيل بـ libmpv — يُجرَّب مشغّل الجهاز"));
                    }
                }
            });
            if (!headers.isEmpty()) {
                mpv.setOptionString("http-header-fields", headers.replace("\n", ","));
                Log.i(TAG, "addon stream headers applied");
            }
            if (startSecs > 5) {
                mpv.setOptionString("start", String.valueOf(startSecs));
            }
            mpvAlive = true;
            mpvView.playFile(url);
            if (!subtitles.isEmpty()) {
                final String[] subs = subtitles.split("\n");
                new Thread(() -> {
                    // Retry until mpv has actually loaded the file
                    // (path/duration known), then add each subtitle once,
                    // Arabic first as delivered.
                    boolean ready = false;
                    for (int attempt = 0; attempt < 15 && mpvAlive && !isFinishing(); attempt++) {
                        try {
                            Double duration = mpvView.getMpv().getPropertyDouble("duration");
                            Double pos = mpvView.getMpv().getPropertyDouble("time-pos");
                            if (pos != null || (duration != null && duration > 0)) {
                                ready = true;
                                break;
                            }
                        } catch (Throwable ignored) {}
                        try { Thread.sleep(1000); } catch (InterruptedException e) { return; }
                    }
                    int added = 0;
                    for (String sub : subs) {
                        if (!sub.trim().isEmpty() && mpvAlive && mpvView != null
                                && !userStopped) {
                            try {
                                mpvView.getMpv().command(new String[]{
                                        "sub-add", sub.trim(), "auto"});
                                added++;
                            } catch (Throwable ignored) {}
                        }
                    }
                    Log.i(TAG, "addon subtitles added=" + added + " ready=" + ready);
                }, "falcon-subs").start();
            }
            Log.i(TAG, legacyVo
                    ? "libmpv started vo=gpu hwdec=mediacodec-copy (legacy_vo)"
                    : "libmpv started vo=mediacodec_embed hwdec=mediacodec");
            root.setOnClickListener(v -> {
                if (!mpvAlive || mpvView == null) return;
                Boolean paused = mpvView.getMpv().getPropertyBoolean("pause");
                boolean next = paused == null || !paused;
                userPaused = next;
                mpvView.getMpv().setPropertyBoolean("pause", next);
                Toast.makeText(this, next ? "أُوقف مؤقتًا" : "يُشغَّل",
                        Toast.LENGTH_SHORT).show();
            });
            watchMpv();
            return true;
        } catch (Throwable t) {
            Log.e(TAG, "libmpv init failed", t);
            mpvAlive = false;
            if (mpvView != null) {
                root.removeView(mpvView);
                mpvView = null;
            }
            return false;
        }
    }

    /** Hide the status once frames flow; fall back if nothing plays. */
    private void watchMpv() {
        new Thread(() -> {
            long deadline = System.currentTimeMillis() + 25000;
            boolean sawProgress = false;
            while (mpvAlive && !isFinishing() && !userStopped) {
                if (userPaused) {
                    deadline = System.currentTimeMillis() + 25000;
                    try { Thread.sleep(700); } catch (InterruptedException e) { return; }
                    continue;
                }
                try {
                    Double pos = mpvView.getMpv().getPropertyDouble("time-pos");
                    if (pos != null) {
                        for (double[] s : segments) {
                            if (pos >= s[0] && pos < s[1] - 0.5) {
                                Log.i(TAG, "sponsorblock skip " + s[0] + "->" + s[1]);
                                mpvView.getMpv().command(new String[]{
                                        "seek", String.valueOf(s[1]), "absolute"});
                                runOnUiThread(() -> Toast.makeText(this,
                                        "تُخطيت رعاية", Toast.LENGTH_SHORT).show());
                                break;
                            }
                        }
                    }
                    if (pos != null && pos > 0) {
                        if (!sawProgress) {
                            sawProgress = true;
                            Log.i(TAG, "libmpv playing time-pos=" + pos);
                            runOnUiThread(() -> status.setVisibility(View.GONE));
                        }
                        Boolean eof = mpvView.getMpv().getPropertyBoolean("eof-reached");
                        if (eof != null && eof) {
                            runOnUiThread(this::finish);
                            return;
                        }
                    } else if (!sawProgress && !userPaused && !userStopped
                            && System.currentTimeMillis() > deadline) {
                        Log.w(TAG, "libmpv produced no frames in 25s, falling back");
                        runOnUiThread(() -> fallbackToNative(
                                "تعذر التشغيل بـ libmpv — يُجرَّب مشغّل الجهاز"));
                        return;
                    }
                } catch (Throwable t) {
                    Log.e(TAG, "libmpv watch failed", t);
                    if (!userStopped && !userPaused) {
                        runOnUiThread(() -> fallbackToNative(
                                "تعذر التشغيل بـ libmpv — يُجرَّب مشغّل الجهاز"));
                    }
                    return;
                }
                try {
                    Thread.sleep(700);
                } catch (InterruptedException e) {
                    return;
                }
            }
        }, "falcon-mpv-watch").start();
    }

    private void fallbackToNative(String message) {
        if (fellBack || isFinishing() || userStopped || userPaused) return;
        fellBack = true;
        mpvAlive = false;
        if (mpvView != null) {
            try {
                mpvView.destroy();
            } catch (Throwable ignored) {
            }
            root.removeView(mpvView);
            mpvView = null;
        }
        status.setVisibility(View.VISIBLE);
        status.setText(message);
        startNativeVideo();
    }

    private void startNativeVideo() {
        video = new VideoView(this);
        root.addView(video, 0, new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.MATCH_PARENT));
        MediaController controller = new MediaController(this);
        controller.setAnchorView(video);
        video.setMediaController(controller);
        java.util.Map<String, String> map = headerMap();
        if (map.isEmpty()) {
            video.setVideoURI(Uri.parse(url));
        } else {
            video.setVideoURI(Uri.parse(url), map);
        }
        video.setOnPreparedListener(mp -> {
            status.setVisibility(View.GONE);
            mp.setOnInfoListener((m, what, extra) -> {
                if (what == MediaPlayer.MEDIA_INFO_BUFFERING_START) {
                    status.setVisibility(View.VISIBLE);
                    status.setText("يُحمَّل…");
                } else if (what == MediaPlayer.MEDIA_INFO_BUFFERING_END) {
                    status.setVisibility(View.GONE);
                }
                return true;
            });
            if (startSecs > 5) video.seekTo((int) (startSecs * 1000));
            video.start();
            controller.show(4000);
        });
        video.setOnErrorListener((mp, what, extra) -> {
            status.setVisibility(View.VISIBLE);
            status.setText(String.format(Locale.US,
                    "تعذر تشغيل هذا المصدر (%d/%d)\nقد يكون محظورًا مناطقيًا أو بصيغة لا يدعمها المشغّل — يُجرَّب مصدر آخر",
                    what, extra));
            return true;
        });
        video.setOnCompletionListener(mp -> finish());
    }

    private void startAudio() {
        TextView big = new TextView(this);
        big.setText(title);
        big.setTextColor(Color.rgb(244, 236, 216));
        big.setTextSize(30);
        big.setGravity(Gravity.CENTER);
        root.addView(big, new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.MATCH_PARENT));
        audio = new MediaPlayer();
        try {
            java.util.Map<String, String> map = headerMap();
            if (map.isEmpty()) {
                audio.setDataSource(this, Uri.parse(url));
            } else {
                audio.setDataSource(this, Uri.parse(url), map);
            }
            audio.setOnPreparedListener(mp -> {
                status.setVisibility(View.GONE);
                mp.start();
            });
            audio.setOnErrorListener((mp, what, extra) -> {
                status.setVisibility(View.VISIBLE);
                status.setText("تعذر تشغيل الصوت — قد يكون المصدر محظورًا مناطقيًا أو معطلًا");
                return true;
            });
            audio.prepareAsync();
        } catch (Exception e) {
            status.setText("تعذر فتح المصدر الصوتي");
        }
        root.setOnClickListener(v -> {
            if (audio == null) return;
            if (audio.isPlaying()) {
                userPaused = true;
                audio.pause();
                Toast.makeText(this, "أُوقف مؤقتًا", Toast.LENGTH_SHORT).show();
            } else {
                userPaused = false;
                audio.start();
                Toast.makeText(this, "يُشغَّل", Toast.LENGTH_SHORT).show();
            }
        });
    }

    private void hideSystemUi() {
        getWindow().getDecorView().setSystemUiVisibility(
                View.SYSTEM_UI_FLAG_FULLSCREEN
                        | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION
                        | View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY
                        | View.SYSTEM_UI_FLAG_LAYOUT_STABLE);
    }

    @Override
    protected void onPause() {
        super.onPause();
        wasPlayingBeforePause = !userPaused && !userStopped && (
                (mpvAlive && mpvView != null
                        && !Boolean.TRUE.equals(mpvView.getMpv().getPropertyBoolean("pause")))
                || (video != null && video.isPlaying())
                || (audio != null && audio.isPlaying()));
        if (mpvAlive && mpvView != null) {
            mpvView.getMpv().setPropertyBoolean("pause", true);
        }
        if (video != null && video.isPlaying()) video.pause();
        if (audio != null && audio.isPlaying()) audio.pause();
    }

    @Override
    protected void onResume() {
        super.onResume();
        hideSystemUi();
        if (!wasPlayingBeforePause || userPaused || userStopped) return;
        wasPlayingBeforePause = false;
        if (mpvAlive && mpvView != null) {
            mpvView.getMpv().setPropertyBoolean("pause", false);
        } else if (video != null) {
            video.start();
        } else if (audio != null) {
            try { audio.start(); } catch (Throwable ignored) {}
        }
    }

    @Override
    protected void onDestroy() {
        stopFdMonitor();
        if (instance == this) instance = null;
        mpvAlive = false;
        if (mpvView != null) {
            try {
                mpvView.destroy();
            } catch (Throwable ignored) {
            }
            mpvView = null;
        }
        if (audio != null) {
            audio.release();
            audio = null;
        }
        if (video != null) video.stopPlayback();
        super.onDestroy();
    }
}
