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
 *  SurfaceView with hwdec=mediacodec-copy; if libmpv fails to start or the
 *  stream never produces frames, it falls back once to the platform
 *  VideoView. Audio keeps the platform MediaPlayer. Rust owns the rest. */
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
    private String url = "";
    private double[][] segments = new double[0][];
    private String title = "Falcon";

    /** SurfaceView backed by libmpv; options set before native init. */
    public static class FalconMpvView extends BaseMPVView {
        public FalconMpvView(Context context, AttributeSet attrs) {
            super(context, attrs);
        }

        @Override
        protected void initOptions() {
            super.initOptions();
            MPV mpv = getMpv();
            mpv.setOptionString("hwdec", "mediacodec-copy");
            mpv.setOptionString("vo", "gpu");
            mpv.setOptionString("gpu-context", "android");
            mpv.setOptionString("tls-verify", "yes");
            mpv.setOptionString("cache", "yes");
            mpv.setOptionString("demuxer-max-bytes", "64MiB");
            mpv.setOptionString("sub-auto", "fuzzy");
            mpv.setOptionString("slang", "ar,ara,arabic,en,eng");
            mpv.setOptionString("alang", "ar,ara,arabic,en,eng");
        }
    }

    public static void pausePlayback() {
        if (instance == null) return;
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
        instance.runOnUiThread(() -> instance.finish());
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
        boolean audioOnly = getIntent().getBooleanExtra("audio", false);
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

        if (audioOnly) {
            startAudio();
        } else if (!startMpv()) {
            startNativeVideo();
        }
    }

    private boolean startMpv() {
        try {
            mpvView = new FalconMpvView(this, null);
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
                    Log.i(TAG, "mpv[" + prefix + "] " + text.trim()));
            mpv.addObserver(new MPV.EventObserver() {
                @Override public void eventProperty(String property) {}
                @Override public void eventProperty(String property, long value) {}
                @Override public void eventProperty(String property, boolean value) {}
                @Override public void eventProperty(String property, String value) {}
                @Override public void eventProperty(String property, double value) {}
                @Override public void eventProperty(String property, MPVNode value) {}
                @Override public void event(int eventId, MPVNode data) {
                    // MPV_EVENT_END_FILE = 7; reason 3 = error in the node map
                    if (eventId == 7 && data != null
                            && data.toString().contains("error")) {
                        Log.w(TAG, "mpv end-file error, falling back");
                        runOnUiThread(() -> fallbackToNative("تعذر التشغيل بـ libmpv — يُجرَّب مشغّل الجهاز"));
                    }
                }
            });
            mpvAlive = true;
            mpvView.playFile(url);
            Log.i(TAG, "libmpv started hwdec=mediacodec-copy");
            root.setOnClickListener(v -> {
                if (!mpvAlive || mpvView == null) return;
                Boolean paused = mpvView.getMpv().getPropertyBoolean("pause");
                boolean next = paused == null || !paused;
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
            while (mpvAlive && !isFinishing()) {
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
                    } else if (!sawProgress && System.currentTimeMillis() > deadline) {
                        Log.w(TAG, "libmpv produced no frames in 25s, falling back");
                        runOnUiThread(() -> fallbackToNative(
                                "تعذر التشغيل بـ libmpv — يُجرَّب مشغّل الجهاز"));
                        return;
                    }
                } catch (Throwable t) {
                    Log.e(TAG, "libmpv watch failed", t);
                    runOnUiThread(() -> fallbackToNative(
                            "تعذر التشغيل بـ libmpv — يُجرَّب مشغّل الجهاز"));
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
        if (fellBack || isFinishing()) return;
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
        video.setVideoURI(Uri.parse(url));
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
            audio.setDataSource(this, Uri.parse(url));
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
                audio.pause();
                Toast.makeText(this, "أُوقف مؤقتًا", Toast.LENGTH_SHORT).show();
            } else {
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
        if (mpvAlive && mpvView != null) {
            mpvView.getMpv().setPropertyBoolean("pause", true);
        }
        if (video != null && video.isPlaying()) video.pause();
    }

    @Override
    protected void onDestroy() {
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
