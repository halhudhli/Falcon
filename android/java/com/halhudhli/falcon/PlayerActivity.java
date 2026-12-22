package com.halhudhli.falcon;

import android.app.Activity;
import android.content.res.Configuration;
import android.graphics.Color;
import android.os.Bundle;
import android.util.AttributeSet;
import android.util.Log;
import android.view.Gravity;
import android.view.View;
import android.view.WindowManager;
import android.widget.Button;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.TextView;
import android.widget.Toast;
import android.widget.SeekBar;
import android.os.Handler;
import android.os.Looper;
import android.app.AlertDialog;

import java.io.File;
import java.io.FileOutputStream;
import java.io.InputStream;

import is.xyz.mpv.BaseMPVView;
import is.xyz.mpv.MPV;
import is.xyz.mpv.MPVNode;

/**
 * Thin Java player shell around libmpv (no Kotlin written by us; the mpv
 * AAR wrapper is a binary dependency only).
 *
 * Safe video path on the owner's MagicPad 3 (Android 17): the old
 * vo=gpu + hwdec=mediacodec-copy path leaked sync_file fds on this tablet
 * until the process died. Default here is vo=mediacodec_embed with
 * hwdec=mediacodec on a SurfaceView; the legacy path survives only behind
 * the "legacy_vo" intent extra (settings rollback switch).
 *
 * Extras: url, title, headers ("Key: Value" lines), subtitles (one URL per
 * line, Arabic first), start (seconds), legacy_vo (boolean).
 */
public class PlayerActivity extends Activity {
    private static final String TAG = "FalconPlayer";

    private FrameLayout root;
    private TextView status;
    private FalconMpvView mpvView;
    private volatile boolean mpvAlive;
    private volatile boolean userStopped;
    private volatile boolean userPaused;
    private String url = "";
    private String title = "Falcon";
    private String headers = "";
    private String subtitles = "";
    private boolean legacyVo;
    private double startSecs;
    private String meta = "";
    // SponsorBlock segments from Rust: meta = "sponsor\tstart-end,start-end"
    private final java.util.List<double[]> sponsorSegs = new java.util.ArrayList<>();
    private long lastSkipAt;
    private LinearLayout bottomBar;
    private LinearLayout topBar;
    private SeekBar seekBar;
    private TextView timeLabel;
    private final Handler uiHandler = new Handler(Looper.getMainLooper());
    private boolean controlsShown = true;
    private boolean userSeeking;
    private long lastTapAt;
    private float lastTapX;
    private int sleepMins;
    private long sleepDeadline;
    private final Runnable hideControls = () -> setControlsVisible(false);

    public static class FalconMpvView extends BaseMPVView {
        private final boolean legacyVo;

        public FalconMpvView(android.content.Context context, AttributeSet attrs,
                             boolean legacyVo) {
            super(context, attrs);
            this.legacyVo = legacyVo;
        }

        @Override
        public void initOptions() {
            MPV mpv = getMpv();
            if (legacyVo) {
                mpv.setOptionString("hwdec", "mediacodec-copy");
                mpv.setOptionString("vo", "gpu");
                mpv.setOptionString("gpu-context", "android");
            } else {
                mpv.setOptionString("hwdec", "mediacodec");
                mpv.setOptionString("vo", "mediacodec_embed");
            }
            mpv.setOptionString("tls-verify", "yes");
            mpv.setOptionString("cache", "yes");
            mpv.setOptionString("cache-secs", "60");
            mpv.setOptionString("demuxer-max-bytes", "150MiB");
            mpv.setOptionString("demuxer-max-back-bytes", "50MiB");
            mpv.setOptionString("network-timeout", "30");
            mpv.setOptionString("sub-auto", "fuzzy");
            mpv.setOptionString("slang", "ar,ara,arabic,en,eng");
            mpv.setOptionString("alang", "ar,ara,arabic,en,eng");
            mpv.setOptionString("user-agent", "Falcon/2.0 (Android tablet; Rust)");
        }

        @Override
        public void postInitOptions() {
        }

        @Override
        public void observeProperties() {
        }
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        url = orEmpty(getIntent().getStringExtra("url"));
        title = orEmpty(getIntent().getStringExtra("title"));
        if (title.isEmpty()) title = "Falcon";
        headers = orEmpty(getIntent().getStringExtra("headers"));
        subtitles = orEmpty(getIntent().getStringExtra("subtitles"));
        meta = orEmpty(getIntent().getStringExtra("meta"));
        parseSponsor(meta);
        legacyVo = getIntent().getBooleanExtra("legacy_vo", false);
        startSecs = getIntent().getDoubleExtra("start", 0);

        root = new FrameLayout(this);
        root.setBackgroundColor(Color.rgb(10, 22, 38)); // sea-night #0a1626, living-sky palette
        status = new TextView(this);
        status.setTextColor(Color.rgb(245, 217, 168)); // horizon gold #f5d9a8
        status.setTextSize(19);
        status.setGravity(Gravity.CENTER);
        status.setText("يُفتح البث…\n" + title);
        root.addView(status, matchParent());
        setContentView(root);

        topBar = new LinearLayout(this);
        topBar.setOrientation(LinearLayout.HORIZONTAL);
        topBar.setGravity(Gravity.CENTER_VERTICAL);
        Button back = controlButton("رجوع", v -> finish());
        topBar.addView(back);
        TextView titleView = new TextView(this);
        titleView.setText(title);
        titleView.setTextColor(Color.rgb(255, 246, 232));
        titleView.setTextSize(20);
        titleView.setPadding(24, 8, 24, 8);
        topBar.addView(titleView);
        FrameLayout.LayoutParams tp = new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.WRAP_CONTENT);
        tp.gravity = Gravity.TOP;
        tp.setMargins(24, 24, 24, 24);
        topBar.setLayoutParams(tp);
        root.addView(topBar);

        bottomBar = new LinearLayout(this);
        bottomBar.setOrientation(LinearLayout.VERTICAL);
        LinearLayout seekRow = new LinearLayout(this);
        seekRow.setOrientation(LinearLayout.HORIZONTAL);
        seekRow.setGravity(Gravity.CENTER_VERTICAL);
        timeLabel = new TextView(this);
        timeLabel.setText("٠:٠٠ / ٠:٠٠");
        timeLabel.setTextColor(Color.rgb(255, 246, 232));
        timeLabel.setTextSize(16);
        seekRow.addView(timeLabel);
        seekBar = new SeekBar(this);
        seekBar.setMax(1000);
        seekBar.setOnSeekBarChangeListener(new SeekBar.OnSeekBarChangeListener() {
            @Override public void onProgressChanged(SeekBar b, int prog, boolean fromUser) {}
            @Override public void onStartTrackingTouch(SeekBar b) { userSeeking = true; showControls(); }
            @Override public void onStopTrackingTouch(SeekBar b) {
                userSeeking = false;
                if (mpvAlive && mpvView != null) {
                    Double dur = mpvView.getMpv().getPropertyDouble("duration");
                    if (dur != null && dur > 0) {
                        mpvView.getMpv().command(new String[]{
                                "seek", String.valueOf(dur * b.getProgress() / 1000.0), "absolute"});
                    }
                }
                showControls();
            }
        });
        seekRow.addView(seekBar, new LinearLayout.LayoutParams(0,
                LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
        bottomBar.addView(seekRow);
        LinearLayout controls = new LinearLayout(this);
        controls.setOrientation(LinearLayout.HORIZONTAL);
        controls.setGravity(Gravity.CENTER);
        controls.addView(controlButton("إيقاف/تشغيل", v -> togglePause()));
        controls.addView(controlButton("رجوع ١٠", v -> seek(-10)));
        controls.addView(controlButton("تقديم ١٠", v -> seek(10)));
        controls.addView(controlButton("الترجمة", v -> showTrackDialog("sub")));
        controls.addView(controlButton("الصوت", v -> showTrackDialog("audio")));
        controls.addView(controlButton("السرعة", v -> cycleSpeed()));
        controls.addView(controlButton("حجم الترجمة", v -> cycleSubSize()));
        controls.addView(controlButton("توقيت الترجمة", v -> cycleSubDelay()));
        controls.addView(controlButton("مؤقّت النوم", v -> cycleSleep()));
        bottomBar.addView(controls);
        FrameLayout.LayoutParams cp = new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.WRAP_CONTENT);
        cp.gravity = Gravity.BOTTOM;
        cp.setMargins(24, 24, 24, 36);
        bottomBar.setLayoutParams(cp);
        root.addView(bottomBar);
        showControls();
        Log.i(TAG, "player controls ready seekbar track-dialog sleep-timer autohide");

        if (!startMpv()) {
            status.setText("تعذّر بدء المشغّل.\nيُرجع إلى القائمة لاختيار مصدر آخر.");
        }
        startFdMonitor();
    }

    private void parseSponsor(String m) {
        if (!m.startsWith("sponsor\t")) return;
        for (String part : m.substring(8).split(",")) {
            String[] ab = part.trim().split("-");
            if (ab.length != 2) continue;
            try {
                double a = Double.parseDouble(ab[0]);
                double b = Double.parseDouble(ab[1]);
                if (b > a) sponsorSegs.add(new double[]{a, b});
            } catch (NumberFormatException ignored) {
            }
        }
        Log.i(TAG, "sponsorblock segments=" + sponsorSegs.size());
    }

    /** Auto-skip a SponsorBlock segment the playhead is inside. */
    private void skipSponsor(Double pos) {
        if (pos == null || sponsorSegs.isEmpty() || userPaused) return;
        long now = System.currentTimeMillis();
        if (now - lastSkipAt < 1500) return;
        for (double[] seg : sponsorSegs) {
            if (pos >= seg[0] && pos < seg[1] - 0.5) {
                lastSkipAt = now;
                mpvView.getMpv().command(new String[]{
                        "seek", String.valueOf(seg[1]), "absolute"});
                Log.i(TAG, "sponsorblock skipped " + seg[0] + "-" + seg[1]);
                runOnUiThread(() -> Toast.makeText(this,
                        "تُخطّي مقطع رعاية تلقائيًا", Toast.LENGTH_SHORT).show());
                return;
            }
        }
    }

    private static String orEmpty(String s) {
        return s == null ? "" : s;
    }

    private FrameLayout.LayoutParams matchParent() {
        return new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.MATCH_PARENT);
    }

    private Button controlButton(String text, View.OnClickListener click) {
        Button b = new Button(this);
        b.setText(text);
        b.setTextColor(Color.rgb(255, 246, 232)); // cloud ivory #fff6e8
        b.setBackgroundColor(Color.argb(165, 18, 35, 58)); // translucent sea panel #12233a
        b.setOnClickListener(click);
        return b;
    }

    private boolean startMpv() {
        try {
            mpvView = new FalconMpvView(this, null, legacyVo);
            root.addView(mpvView, 0, matchParent());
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
                    Log.i(TAG, "mpv[" + prefix + "] " + sanitize(text.trim())));
            mpv.addObserver(new MPV.EventObserver() {
                @Override public void eventProperty(String p) {}
                @Override public void eventProperty(String p, long v) {}
                @Override public void eventProperty(String p, boolean v) {}
                @Override public void eventProperty(String p, String v) {}
                @Override public void eventProperty(String p, double v) {}
                @Override public void eventProperty(String p, MPVNode v) {}
                @Override public void event(int eventId, MPVNode data) {
                    if (eventId == 7 && data != null && !userStopped && !userPaused
                            && data.toString().contains("error")) {
                        Log.w(TAG, "mpv end-file error");
                        runOnUiThread(() -> { status.setVisibility(View.VISIBLE); showControls(); });
                        runOnUiThread(() -> status.setText(
                                "تعذّر فتح هذا المصدر.\nيُرجع لاختيار مصدر آخر."));
                    }
                }
            });
            // Addon proxyHeaders: one "Key: Value" per line from Rust.
            // change-list append keeps commas inside values intact.
            // Headers applied BEFORE loadfile (playFile below).
            // User-Agent goes to the user-agent option alone,
            // never inside http-header-fields (Mawj/Claude).
            {
                try {
                    mpv.command(new String[]{"change-list", "http-header-fields", "clr", ""});
                } catch (Throwable ignored) {
                }
                int applied = 0;
                for (String line : headers.split("\n")) {
                    String h = line.trim();
                    if (h.isEmpty() || h.regionMatches(true, 0, "Range:", 0, 6)) continue;
                    if (h.regionMatches(true, 0, "User-Agent:", 0, 11)) {
                        String ua = h.substring(11).trim();
                        if (!ua.isEmpty()) mpv.setOptionString("user-agent", ua);
                        continue;
                    }
                    try {
                        mpv.command(new String[]{
                                "change-list", "http-header-fields", "append", h});
                        applied++;
                    } catch (Throwable ignored) {
                    }
                }
                Log.i(TAG, "addon stream headers applied=" + applied);
            }
            if (startSecs > 1) {
                mpv.setOptionString("start", String.valueOf(startSecs));
            }
            mpvAlive = true;
            android.content.SharedPreferences prefs = getSharedPreferences("player", MODE_PRIVATE);
            float savedSize = prefs.getFloat("sub_size", 0);
            if (savedSize > 0) mpv.setPropertyDouble("sub-font-size", savedSize);
            float savedDelay = prefs.getFloat("sub_delay", 0);
            if (savedDelay != 0) mpv.setPropertyDouble("sub-delay", savedDelay);
            final long loadAt = System.currentTimeMillis();
            mpvView.playFile(url);
            Log.i(TAG, "player loadfile issued resume=" + startSecs);
            addSubtitlesAsync();
            Log.i(TAG, legacyVo
                    ? "libmpv started vo=gpu hwdec=mediacodec-copy (legacy_vo)"
                    : "libmpv started vo=mediacodec_embed hwdec=mediacodec");
            attachTap(mpvView); attachTap(root);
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

    private void addSubtitlesAsync() {
        if (subtitles.isEmpty()) return;
        final String[] subs = subtitles.split("\n");
        new Thread(() -> {
            boolean ready = false;
            for (int attempt = 0; attempt < 20 && mpvAlive && !isFinishing(); attempt++) {
                try {
                    Double duration = mpvView.getMpv().getPropertyDouble("duration");
                    Double pos = mpvView.getMpv().getPropertyDouble("time-pos");
                    if (pos != null || (duration != null && duration > 0)) {
                        ready = true;
                        break;
                    }
                } catch (Throwable ignored) {
                }
                try {
                    Thread.sleep(1000);
                } catch (InterruptedException e) {
                    return;
                }
            }
            int added = 0;
            for (String sub : subs) {
                if (!sub.trim().isEmpty() && mpvAlive && mpvView != null && !userStopped) {
                    try {
                        mpvView.getMpv().command(new String[]{
                                "sub-add", sub.trim(), "auto"});
                        added++;
                    } catch (Throwable ignored) {
                    }
                }
            }
            Log.i(TAG, "addon subtitles added=" + added + " ready=" + ready);
        }, "falcon-subs").start();
    }

    /** Hide the status once frames flow; report honestly if none do. */
    private void watchMpv() {
        new Thread(() -> {
            long deadline = System.currentTimeMillis() + 30000;
            boolean sawProgress = false;
            while (mpvAlive && !isFinishing() && !userStopped) {
                if (userPaused) {
                    deadline = System.currentTimeMillis() + 30000;
                }
                try {
                    Double pos = mpvView.getMpv().getPropertyDouble("time-pos");
                    if (pos != null && pos > 0) {
                        if (!sawProgress) {
                            sawProgress = true;
                            Log.i(TAG, "libmpv playing time-pos=" + pos);
                            runOnUiThread(() -> status.setVisibility(View.GONE));
                        }
                        saveProgress(pos);
                        skipSponsor(pos);
                        updateSeekUi(pos);
                        if (sleepDeadline > 0 && System.currentTimeMillis() > sleepDeadline) {
                            sleepDeadline = 0;
                            userPaused = true;
                            mpvView.getMpv().setPropertyBoolean("pause", true);
                            runOnUiThread(() -> { showControls(); Toast.makeText(this,
                                    "أُوقف بمؤقّت النوم", Toast.LENGTH_LONG).show(); });
                        }
                        Boolean eof = mpvView.getMpv().getPropertyBoolean("eof-reached");
                        if (eof != null && eof) {
                            runOnUiThread(this::finish);
                            return;
                        }
                    } else if (!sawProgress && !userPaused
                            && System.currentTimeMillis() > deadline) {
                        Log.w(TAG, "libmpv produced no frames in 30s");
                        runOnUiThread(() -> status.setText(
                                "المصدر بطيء أو متعذّر.\nيُرجع لاختيار مصدر آخر."));
                        return;
                    }
                } catch (Throwable t) {
                    Log.e(TAG, "libmpv watch failed", t);
                    return;
                }
                try {
                    Thread.sleep(700);
                } catch (InterruptedException e) {
                    return;
                }
            }
        }, "falcon-watch").start();
    }

    /**
     * Passive watchdog: every 10s log open-fd counts (total, sync_file,
     * dmabuf) and RSS. The legacy vo=gpu path leaked sync_file fds on this
     * tablet; a flat count over 30-60 minutes is the stage-A gate.
     */
    private void startFdMonitor() {
        new Thread(() -> {
            while (!isFinishing() && !userStopped) {
                try {
                    File[] fds = new File("/proc/self/fd").listFiles();
                    int total = fds == null ? -1 : fds.length;
                    int sync = 0;
                    int dmabuf = 0;
                    if (fds != null) {
                        for (File fd : fds) {
                            try {
                                String target = android.system.Os.readlink(
                                        fd.getAbsolutePath());
                                if (target.contains("sync_file")) sync++;
                                if (target.contains("dmabuf")) dmabuf++;
                            } catch (Throwable ignored) {
                            }
                        }
                    }
                    long rssKb = -1;
                    try {
                        java.util.List<String> lines = java.nio.file.Files.readAllLines(
                                java.nio.file.Paths.get("/proc/self/status"));
                        for (String line : lines) {
                            if (line.startsWith("VmRSS:")) {
                                rssKb = Long.parseLong(
                                        line.replaceAll("[^0-9]", ""));
                                break;
                            }
                        }
                    } catch (Throwable ignored) {
                    }
                    Log.i(TAG, "falcon-fd count=" + total
                            + " sync_file=" + sync
                            + " dmabuf=" + dmabuf
                            + " rss_kb=" + rssKb);
                } catch (Throwable ignored) {
                }
                try {
                    Thread.sleep(10000);
                } catch (InterruptedException e) {
                    return;
                }
            }
        }, "falcon-fd-monitor").start();
    }

    private void attachTap(View v) {
        v.setOnClickListener(view -> {
            long now = System.currentTimeMillis();
            if (now - lastTapAt < 350) {
                float w = view.getWidth();
                seek(lastTapX > w / 2 ? 10 : -10);
                Toast.makeText(this, lastTapX > w / 2 ? "تقديم ١٠" : "رجوع ١٠",
                        Toast.LENGTH_SHORT).show();
                lastTapAt = 0;
            } else {
                lastTapAt = now;
                setControlsVisible(!controlsShown);
                if (controlsShown) showControls();
            }
        });
        v.setOnTouchListener((view, ev) -> {
            if (ev.getAction() == android.view.MotionEvent.ACTION_DOWN) lastTapX = ev.getX();
            return false;
        });
    }

    private void setControlsVisible(boolean show) {
        controlsShown = show;
        int vis = show ? View.VISIBLE : View.GONE;
        if (bottomBar != null) bottomBar.setVisibility(vis);
        if (topBar != null) topBar.setVisibility(vis);
    }

    private void showControls() {
        setControlsVisible(true);
        uiHandler.removeCallbacks(hideControls);
        uiHandler.postDelayed(hideControls, 4000);
    }

    private static String fmtTime(double secs) {
        long t = Math.max(0, (long) secs);
        long h = t / 3600, m = (t % 3600) / 60, sec = t % 60;
        return h > 0 ? String.format(java.util.Locale.US, "%d:%02d:%02d", h, m, sec)
                : String.format(java.util.Locale.US, "%d:%02d", m, sec);
    }

    private void updateSeekUi(Double pos) {
        if (pos == null || seekBar == null) return;
        Double dur = mpvView.getMpv().getPropertyDouble("duration");
        Boolean cache = mpvView.getMpv().getPropertyBoolean("paused-for-cache");
        runOnUiThread(() -> {
            if (!userSeeking && dur != null && dur > 0) {
                seekBar.setProgress((int) (1000 * pos / dur));
            }
            timeLabel.setText(fmtTime(pos) + " / " + fmtTime(dur == null ? 0 : dur)
                    + (cache != null && cache ? "  ·  يُحمَّل…" : ""));
        });
    }

    private void cycleSleep() {
        sleepMins = sleepMins == 0 ? 15 : sleepMins == 15 ? 30 : sleepMins == 30 ? 60 : 0;
        sleepDeadline = sleepMins == 0 ? 0
                : System.currentTimeMillis() + sleepMins * 60000L;
        Toast.makeText(this, sleepMins == 0 ? "أُلغي مؤقّت النوم"
                : "مؤقّت النوم " + sleepMins + " دقيقة", Toast.LENGTH_SHORT).show();
        showControls();
    }

    /** Track picker with real language/title names, not blind cycling. */
    private void showTrackDialog(String type) {
        if (!mpvAlive || mpvView == null) return;
        showControls();
        java.util.List<String> labels = new java.util.ArrayList<>();
        java.util.List<String> ids = new java.util.ArrayList<>();
        if ("sub".equals(type)) { labels.add("دون ترجمة"); ids.add("no"); }
        try {
            String count = mpvView.getMpv().getPropertyString("track-list/count");
            int n = count == null ? 0 : Integer.parseInt(count.trim());
            for (int i = 0; i < n; i++) {
                String t = mpvView.getMpv().getPropertyString("track-list/" + i + "/type");
                if (!type.equals(t)) continue;
                String id = mpvView.getMpv().getPropertyString("track-list/" + i + "/id");
                String lang = mpvView.getMpv().getPropertyString("track-list/" + i + "/lang");
                String ttl = mpvView.getMpv().getPropertyString("track-list/" + i + "/title");
                String sel = mpvView.getMpv().getPropertyString("track-list/" + i + "/selected");
                StringBuilder label = new StringBuilder();
                if ("yes".equals(sel)) label.append("✓ ");
                label.append(lang == null || lang.isEmpty() ? "مسار " + id : lang);
                if (ttl != null && !ttl.isEmpty()) label.append(" — ").append(ttl);
                labels.add(label.toString());
                ids.add(id == null ? "" : id);
            }
        } catch (Throwable ignored) {
        }
        if (labels.isEmpty() || (labels.size() == 1 && "sub".equals(type))) {
            Toast.makeText(this, "sub".equals(type)
                    ? "لا مسارات ترجمة في هذا المصدر" : "لا مسارات صوت أخرى",
                    Toast.LENGTH_SHORT).show();
            return;
        }
        new AlertDialog.Builder(this)
                .setTitle("sub".equals(type) ? "الترجمة" : "الصوت")
                .setItems(labels.toArray(new String[0]), (d, which) -> {
                    mpvView.getMpv().setPropertyString(
                            "sub".equals(type) ? "sid" : "aid", ids.get(which));
                    Toast.makeText(this, labels.get(which), Toast.LENGTH_SHORT).show();
                    showControls();
                })
                .show();
    }

    private void togglePause() {
        if (!mpvAlive || mpvView == null) return;
        Boolean paused = mpvView.getMpv().getPropertyBoolean("pause");
        boolean next = paused == null || !paused;
        userPaused = next;
        mpvView.getMpv().setPropertyBoolean("pause", next);
        Toast.makeText(this, next ? "أُوقف مؤقتًا" : "يُشغَّل",
                Toast.LENGTH_SHORT).show();
        showControls();
    }

    private void seek(int secs) {
        if (!mpvAlive || mpvView == null) return;
        mpvView.getMpv().command(new String[]{"seek", String.valueOf(secs), "relative"});
    }

    private void cycleTrack(String prop) {
        if (!mpvAlive || mpvView == null) return;
        mpvView.getMpv().command(new String[]{"cycle", prop});
        Toast.makeText(this, "sid".equals(prop) ? "بُدّلت الترجمة" : "بُدّل الصوت",
                Toast.LENGTH_SHORT).show();
    }

    private void cycleSpeed() {
        if (!mpvAlive || mpvView == null) return;
        Double speed = mpvView.getMpv().getPropertyDouble("speed");
        double next = speed == null ? 1.25 : speed >= 2.0 ? 0.75 : speed + 0.25;
        mpvView.getMpv().setPropertyDouble("speed", next);
        Toast.makeText(this, "السرعة " + next + "×", Toast.LENGTH_SHORT).show();
    }

    private void cycleSubSize() {
        if (!mpvAlive || mpvView == null) return;
        Double size = mpvView.getMpv().getPropertyDouble("sub-font-size");
        double next = size == null ? 64 : size >= 88 ? 40 : size + 12;
        mpvView.getMpv().setPropertyDouble("sub-font-size", next);
        getSharedPreferences("player", MODE_PRIVATE).edit().putFloat("sub_size", (float) next).apply();
        Toast.makeText(this, "حجم الترجمة " + (int) next, Toast.LENGTH_SHORT).show();
    }

    private void cycleSubDelay() {
        if (!mpvAlive || mpvView == null) return;
        Double delay = mpvView.getMpv().getPropertyDouble("sub-delay");
        double next = delay == null ? 0.5 : delay >= 2.0 ? -1.0 : delay + 0.5;
        mpvView.getMpv().setPropertyDouble("sub-delay", next);
        getSharedPreferences("player", MODE_PRIVATE).edit().putFloat("sub_delay", (float) next).apply();
        Toast.makeText(this, "توقيت الترجمة " + next + " ث", Toast.LENGTH_SHORT).show();
    }

    /** Strip URLs to host only before anything reaches a log. */
    private static String sanitize(String text) {
        return text.replaceAll("https?://[^\\s/]+\\S*", "https://host/…");
    }

    @Override
    public void onConfigurationChanged(Configuration newConfig) {
        super.onConfigurationChanged(newConfig);
    }

    private long lastProgressSave;

    private void saveProgress(Double pos) {
        if (meta.isEmpty() || pos == null || pos < 5) return;
        long now = System.currentTimeMillis();
        if (now - lastProgressSave < 5000) return;
        lastProgressSave = now;
        try {
            String[] parts = meta.split("\t", -1);
            if (parts.length < 3) return;
            Double dur = mpvView.getMpv().getPropertyDouble("duration");
            String json = "{\"id\":\"" + parts[0] + "\",\"typ\":\"" + parts[1]
                    + "\",\"video\":\"" + parts[2] + "\",\"pos\":" + pos
                    + ",\"dur\":" + (dur == null ? 0 : dur) + "}";
            File f = new File(getFilesDir(), "progress.json");
            try (FileOutputStream out = new FileOutputStream(f)) {
                out.write(json.getBytes("UTF-8"));
            }
        } catch (Throwable ignored) {
        }
    }

    @Override
    protected void onPause() {
        super.onPause();
        // Leaving the player (home/recents) must not keep audio running
        // unseen, and the exact position is saved for resume.
        if (mpvAlive && mpvView != null && !isFinishing()) {
            try {
                Double pos = mpvView.getMpv().getPropertyDouble("time-pos");
                lastProgressSave = 0;
                saveProgress(pos);
                Boolean paused = mpvView.getMpv().getPropertyBoolean("pause");
                if (paused == null || !paused) {
                    userPaused = true;
                    mpvView.getMpv().setPropertyBoolean("pause", true);
                }
            } catch (Throwable ignored) {
            }
        }
    }

    @Override
    protected void onDestroy() {
        userStopped = true;
        uiHandler.removeCallbacks(hideControls);
        if (mpvAlive && mpvView != null) {
            try {
                Double pos = mpvView.getMpv().getPropertyDouble("time-pos");
                lastProgressSave = 0;
                saveProgress(pos);
                mpvView.getMpv().command(new String[]{"stop"});
            } catch (Throwable ignored) {
            }
        }
        mpvAlive = false;
        super.onDestroy();
    }
}
