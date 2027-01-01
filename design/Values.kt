// Written by blazer build from design/values.tokens.json: change the values there, and build again.
package blazer

import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.runtime.Immutable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.shadow.Shadow
import androidx.compose.ui.text.font.DeviceFontFamilyName
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.DpOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

@Immutable
class Colors(
    val ground: Color,
    val surface: Color,
    val sunk: Color,
    val line: Color,
    val lineStrong: Color,
    val ink: Color,
    val ink2: Color,
    val ink3: Color,
    val ink4: Color,
    val accent: Color,
    val accentFill: Color,
    val onAccent: Color,
    val accentInk: Color,
    val accentWash: Color,
    val accentRing: Color,
    val good: Color,
    val goodInk: Color,
    val goodWash: Color,
    val warn: Color,
    val warnInk: Color,
    val warnWash: Color,
    val warnDeep: Color,
    val bad: Color,
    val badInk: Color,
    val onBad: Color,
    val badWash: Color,
    val robot: Color,
    val robotInk: Color,
    val robotWash: Color,
    val briefFill: Color,
    val onBrief: Color,
    val thumb: Color,
    val shadowFloat: Color,
    val shadowEdge: Color,
)

val LightColors = Colors(
    ground = Color(0xFFF5F5F2),
    surface = Color(0xFFFFFFFF),
    sunk = Color(0xFFF1F0EC),
    line = Color(0xFFE6E4DE),
    lineStrong = Color(0xFFD3D0C8),
    ink = Color(0xFF161615),
    ink2 = Color(0xFF52514E),
    ink3 = Color(0xFF6B6963),
    ink4 = Color(0xFFB9B6AD),
    accent = Color(0xFF2A78D6),
    accentFill = Color(0xFF256ABF),
    onAccent = Color(0xFFFFFFFF),
    accentInk = Color(0xFF1F62B5),
    accentWash = Color(0xFFE8F1FC),
    accentRing = Color(0x2E2A78D6),
    good = Color(0xFF0CA30C),
    goodInk = Color(0xFF1A7A2E),
    goodWash = Color(0xFFE9F6EC),
    warn = Color(0xFFFAB219),
    warnInk = Color(0xFF8A5300),
    warnWash = Color(0xFFFDF3DC),
    warnDeep = Color(0xFF5C3A00),
    bad = Color(0xFFD03B3B),
    badInk = Color(0xFFB42626),
    onBad = Color(0xFFFFFFFF),
    badWash = Color(0xFFFBEAEA),
    robot = Color(0xFF7A52E0),
    robotInk = Color(0xFF5B3CC4),
    robotWash = Color(0xFFF0EBFC),
    briefFill = Color(0xFFA53A86),
    onBrief = Color(0xFFFFFFFF),
    thumb = Color(0xFFFFFFFF),
    shadowFloat = Color(0x29161615),
    shadowEdge = Color(0x0F161615),
)

val DarkColors = Colors(
    ground = Color(0xFF0E0E0F),
    surface = Color(0xFF18181A),
    sunk = Color(0xFF232325),
    line = Color(0xFF29292C),
    lineStrong = Color(0xFF3A3A3E),
    ink = Color(0xFFF2F1ED),
    ink2 = Color(0xFFC3C2B7),
    ink3 = Color(0xFF9B998F),
    ink4 = Color(0xFF55534F),
    accent = Color(0xFF3987E5),
    accentFill = Color(0xFF3987E5),
    onAccent = Color(0xFF0B1626),
    accentInk = Color(0xFF7FB0F0),
    accentWash = Color(0x293987E5),
    accentRing = Color(0x473987E5),
    good = Color(0xFF0CA30C),
    goodInk = Color(0xFF4CC764),
    goodWash = Color(0x240CA30C),
    warn = Color(0xFFFAB219),
    warnInk = Color(0xFFF2BD4B),
    warnWash = Color(0x1FFAB219),
    warnDeep = Color(0xFFF6D38A),
    bad = Color(0xFFD03B3B),
    badInk = Color(0xFFFF8A80),
    onBad = Color(0xFF2B0B08),
    badWash = Color(0x29D03B3B),
    robot = Color(0xFF9D82F2),
    robotInk = Color(0xFFC0ADF7),
    robotWash = Color(0x299D82F2),
    briefFill = Color(0xFFB84A97),
    onBrief = Color(0xFFFFFFFF),
    thumb = Color(0xFFFFFFFF),
    shadowFloat = Color(0x8C000000),
    shadowEdge = Color(0x14FFFFFF),
)

object Values {
    object radius {
        val mark = 3.dp
        val badge = 4.dp
        val control = 7.dp
        val float = 9.dp
        val well = 10.dp
        val card = 12.dp
        val panel = 16.dp
        val chip = 16.dp
    }
    object space {
        val _1 = 4.dp
        val _2 = 8.dp
        val _3 = 12.dp
        val _4 = 16.dp
        val _5 = 20.dp
        val _6 = 24.dp
        val _7 = 32.dp
        val _8 = 48.dp
    }
    object type {
        object family {
            val sans = FontFamily.SansSerif
            val mono = FontFamily.Monospace
        }
        object size {
            val badge = 11.sp
            val caption = 12.sp
            val label = 13.sp
            val body = 14.sp
            val row = 15.sp
            val title = 17.sp
            val heading = 22.sp
        }
        object line {
            val badge = 16.sp
            val caption = 16.sp
            val label = 18.sp
            val body = 20.sp
            val row = 21.sp
            val title = 24.sp
            val heading = 28.sp
        }
        object weight {
            val regular = FontWeight(400)
            val medium = FontWeight(500)
            val strong = FontWeight(600)
        }
    }
    object state {
        val hover = 0.08f
        val pressed = 0.12f
        val disabled = 0.38f
    }
    object shadow {
        fun float(colors: Colors): List<Shadow> = listOf(Shadow(radius = 32.dp, color = colors.shadowFloat, spread = 0.dp, offset = DpOffset(0.dp, 12.dp)), Shadow(radius = 0.dp, color = colors.shadowEdge, spread = 1.dp, offset = DpOffset(0.dp, 0.dp)))
    }
    object motion {
        object duration {
            val quick = 120
            val slide = 220
            val state = 200
            val press = 280
            val ripple = 450
        }
        object easing {
            val quick = CubicBezierEasing(0.2f, 0.7f, 0.2f, 1f)
            val spring = CubicBezierEasing(0.34f, 1.56f, 0.64f, 1f)
            val ripple = CubicBezierEasing(0f, 0f, 0.58f, 1f)
        }
        object press {
            val chip = 0.92f
            val button = 0.95f
            val thumb = 1.2f
        }
        object ripple {
            val opacity = 0.22f
            val scale = 2.6f
        }
    }
}

fun named(colors: Colors): Map<String, Any> = mapOf(
    "--blazer-color-ground" to colors.ground,
    "--blazer-color-surface" to colors.surface,
    "--blazer-color-sunk" to colors.sunk,
    "--blazer-color-line" to colors.line,
    "--blazer-color-line-strong" to colors.lineStrong,
    "--blazer-color-ink" to colors.ink,
    "--blazer-color-ink-2" to colors.ink2,
    "--blazer-color-ink-3" to colors.ink3,
    "--blazer-color-ink-4" to colors.ink4,
    "--blazer-color-accent" to colors.accent,
    "--blazer-color-accent-fill" to colors.accentFill,
    "--blazer-color-on-accent" to colors.onAccent,
    "--blazer-color-accent-ink" to colors.accentInk,
    "--blazer-color-accent-wash" to colors.accentWash,
    "--blazer-color-accent-ring" to colors.accentRing,
    "--blazer-color-good" to colors.good,
    "--blazer-color-good-ink" to colors.goodInk,
    "--blazer-color-good-wash" to colors.goodWash,
    "--blazer-color-warn" to colors.warn,
    "--blazer-color-warn-ink" to colors.warnInk,
    "--blazer-color-warn-wash" to colors.warnWash,
    "--blazer-color-warn-deep" to colors.warnDeep,
    "--blazer-color-bad" to colors.bad,
    "--blazer-color-bad-ink" to colors.badInk,
    "--blazer-color-on-bad" to colors.onBad,
    "--blazer-color-bad-wash" to colors.badWash,
    "--blazer-color-robot" to colors.robot,
    "--blazer-color-robot-ink" to colors.robotInk,
    "--blazer-color-robot-wash" to colors.robotWash,
    "--blazer-color-brief-fill" to colors.briefFill,
    "--blazer-color-on-brief" to colors.onBrief,
    "--blazer-color-thumb" to colors.thumb,
    "--blazer-color-shadow-float" to colors.shadowFloat,
    "--blazer-color-shadow-edge" to colors.shadowEdge,
    "--blazer-radius-mark" to Values.radius.mark,
    "--blazer-radius-badge" to Values.radius.badge,
    "--blazer-radius-control" to Values.radius.control,
    "--blazer-radius-float" to Values.radius.float,
    "--blazer-radius-well" to Values.radius.well,
    "--blazer-radius-card" to Values.radius.card,
    "--blazer-radius-panel" to Values.radius.panel,
    "--blazer-radius-chip" to Values.radius.chip,
    "--blazer-space-1" to Values.space._1,
    "--blazer-space-2" to Values.space._2,
    "--blazer-space-3" to Values.space._3,
    "--blazer-space-4" to Values.space._4,
    "--blazer-space-5" to Values.space._5,
    "--blazer-space-6" to Values.space._6,
    "--blazer-space-7" to Values.space._7,
    "--blazer-space-8" to Values.space._8,
    "--blazer-type-family-sans" to Values.type.family.sans,
    "--blazer-type-family-mono" to Values.type.family.mono,
    "--blazer-type-size-badge" to Values.type.size.badge,
    "--blazer-type-size-caption" to Values.type.size.caption,
    "--blazer-type-size-label" to Values.type.size.label,
    "--blazer-type-size-body" to Values.type.size.body,
    "--blazer-type-size-row" to Values.type.size.row,
    "--blazer-type-size-title" to Values.type.size.title,
    "--blazer-type-size-heading" to Values.type.size.heading,
    "--blazer-type-line-badge" to Values.type.line.badge,
    "--blazer-type-line-caption" to Values.type.line.caption,
    "--blazer-type-line-label" to Values.type.line.label,
    "--blazer-type-line-body" to Values.type.line.body,
    "--blazer-type-line-row" to Values.type.line.row,
    "--blazer-type-line-title" to Values.type.line.title,
    "--blazer-type-line-heading" to Values.type.line.heading,
    "--blazer-type-weight-regular" to Values.type.weight.regular,
    "--blazer-type-weight-medium" to Values.type.weight.medium,
    "--blazer-type-weight-strong" to Values.type.weight.strong,
    "--blazer-state-hover" to Values.state.hover,
    "--blazer-state-pressed" to Values.state.pressed,
    "--blazer-state-disabled" to Values.state.disabled,
    "--blazer-shadow-float" to Values.shadow.float(colors),
    "--blazer-motion-duration-quick" to Values.motion.duration.quick,
    "--blazer-motion-duration-slide" to Values.motion.duration.slide,
    "--blazer-motion-duration-state" to Values.motion.duration.state,
    "--blazer-motion-duration-press" to Values.motion.duration.press,
    "--blazer-motion-duration-ripple" to Values.motion.duration.ripple,
    "--blazer-motion-easing-quick" to Values.motion.easing.quick,
    "--blazer-motion-easing-spring" to Values.motion.easing.spring,
    "--blazer-motion-easing-ripple" to Values.motion.easing.ripple,
    "--blazer-motion-press-chip" to Values.motion.press.chip,
    "--blazer-motion-press-button" to Values.motion.press.button,
    "--blazer-motion-press-thumb" to Values.motion.press.thumb,
    "--blazer-motion-ripple-opacity" to Values.motion.ripple.opacity,
    "--blazer-motion-ripple-scale" to Values.motion.ripple.scale,
)
