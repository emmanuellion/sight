package app.sight;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.view.View;

/**
 * A player's ping over the last 5 minutes (Sight.history), a bar every 2 s, the newest on the
 * right: green, orange when 2 % of their voice was lost, red from 5 %. Read again every 2 s while
 * shown.
 */
public class PingChart extends View {
    /** Sight.history keeps 150 samples: the time scale stays the same as it fills. */
    private static final int SLOTS = 150;
    private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final String who;
    private int[] ping = new int[0], loss = new int[0];
    private final Runnable read = new Runnable() {
        @Override
        public void run() {
            read();
            postDelayed(this, 2000);
        }
    };

    public PingChart(Context c, String who) {
        super(c);
        this.who = who;
        paint.setTextSize(android.util.TypedValue.applyDimension(android.util.TypedValue.COMPLEX_UNIT_SP, 11, getResources().getDisplayMetrics()));
    }

    @Override
    protected void onAttachedToWindow() {
        super.onAttachedToWindow();
        post(read);
    }

    @Override
    protected void onDetachedFromWindow() {
        removeCallbacks(read);
        super.onDetachedFromWindow();
    }

    private void read() {
        String all = Sight.history(who);
        String[] lines = all.isEmpty() ? new String[0] : all.split("\n");
        ping = new int[lines.length];
        loss = new int[lines.length];
        int known = 0, worst = 0;
        long sum = 0;
        for (int i = 0; i < lines.length; i++) {
            String[] f = lines[i].split(" ");
            ping[i] = f.length == 2 ? parse(f[0]) : -1;
            loss[i] = f.length == 2 ? parse(f[1]) : -1;
            if (ping[i] >= 0) {
                known++;
                sum += ping[i];
            }
            worst = Math.max(worst, loss[i]);
        }
        setContentDescription(known == 0 ? "Historique de la connexion : mesure en cours"
                : "Ping moyen sur " + (lines.length * 2 / 60 + 1) + " min : " + sum / known + " ms, perte au pire " + Math.max(worst, 0) + " %");
        invalidate();
    }

    private static int parse(String s) {
        try {
            return Integer.parseInt(s);
        } catch (NumberFormatException e) {
            return -1;
        }
    }

    @Override
    protected void onDraw(Canvas c) {
        float w = getWidth(), h = getHeight(), text = paint.getTextSize() + 4;
        int top = 100; // a scale of at least 100 ms: a good connection shows low bars
        for (int p : ping) top = Math.max(top, p);
        float slot = w / SLOTS, bar = Math.max(1, slot * 0.7f), floor = h, room = h - text;
        Context ctx = getContext();
        paint.setColor(ctx.getColor(R.color.line));
        c.drawRect(0, floor - 1, w, floor, paint);
        int from = Math.max(0, ping.length - SLOTS);
        for (int i = from; i < ping.length; i++) {
            float x = w - (ping.length - i) * slot;
            if (ping[i] < 0) { // unknown: a grey stub
                paint.setColor(ctx.getColor(R.color.idle));
                c.drawRect(x, floor - 2, x + bar, floor, paint);
                continue;
            }
            paint.setColor(ctx.getColor(loss[i] >= 5 ? R.color.hangup : loss[i] >= 2 ? R.color.fair : R.color.voice));
            c.drawRect(x, floor - Math.max(2, room * ping[i] / top), x + bar, floor, paint);
        }
        paint.setColor(ctx.getColor(R.color.muted));
        c.drawText(top + " ms", 0, paint.getTextSize(), paint); // the scale's top
    }
}
