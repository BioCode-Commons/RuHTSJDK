//! The parts of Date that differ between Nashorn and the engine.

use super::host::{argument, stop_unavailable, type_error};
use crate::htsjdk::samtools::util::Iso8601Date;
use boa_engine::{
    context::HostHooks, Context, JsResult, JsString, JsValue, NativeFunction, Source,
};

/// The local time of a script is that of all dates of this library.
pub(crate) struct Hooks;
impl HostHooks for Hooks {
    fn local_timezone_offset_seconds(&self, seconds: i64) -> i32 {
        (Iso8601Date::offsetAt(None, seconds.saturating_mul(1000)) / 1000) as i32
    }
}

/// Nashorn reads a date with a time but without a zone as UTC. Other texts
/// than those of ECMAScript 5.1 have rules of their own there, so they stop
/// the script. Local time becomes UTC by the formula of ECMAScript 5.1, section
/// 15.9.1.9. The engine takes the offset at another instant, which is wrong in
/// the hours around a change of the clocks.
const DATES: &str = r#"(function (global, name, offset, zone, unknown) {
    function define(object, name, value) {
        Object.defineProperty(value, "name", { value: name });
        Object.defineProperty(object, name,
            { value: value, writable: true, enumerable: false, configurable: true });
    }
    var parse = Date.parse, UTC = Date.UTC, plain = Date.prototype;
    var text = plain.toString, time = plain.toTimeString, day = plain.toDateString;
    var universal = plain.toUTCString, iso = plain.toISOString;
    // Before 1900 Java gives a zone its present standard offset.
    var standard = offset(UTC(1890, 0));
    function utc(local) { return local - offset(local - standard); }
    var format = /^\d{4}(-\d\d(-\d\d)?)?(T\d\d:\d\d(:\d\d(\.\d{3})?)?(Z|[+-]\d\d:\d\d)?)?$/;
    function read(value) {
        var parts = format.exec(value);
        if (!parts) unknown(value);
        return parse(parts[3] && !parts[6] ? value + "Z" : value);
    }
    define(global, name, function (value) {
        if (arguments.length > 1) return utc(UTC.apply(Date, arguments));
        return typeof value === "string" ? read(value) : value;
    });
    define(Date, "parse", function parse(value) { return read(String(value)); });
    ["Milliseconds", "Seconds", "Minutes", "Hours", "Date", "Month", "FullYear"].forEach(
        function (part) {
            var set = Date.prototype["setUTC" + part];
            function change() {
                var local = new Date(this.getTime() + offset(this.getTime()));
                set.apply(local, arguments);
                return this.setTime(utc(local.getTime()));
            }
            Object.defineProperty(change, "length", { value: set.length });
            define(Date.prototype, "set" + part, change);
        });
    define(Date.prototype, "setYear", function (year) {
        return this.setFullYear(new Date(UTC(year, 0)).getUTCFullYear());
    });
    function west(offset) { return -offset / 60000 | 0; }
    define(Date.prototype, "getTimezoneOffset", function () {
        var time = this.getTime();
        return isNaN(time) ? time : west(offset(time));
    });
    function two(number) { return (number < 10 ? "0" : "") + number; }
    // Nashorn writes the year -99 as 000-99, and the engine as -0099.
    function dated(text) { return text.replace(/-0*(\d+)(?= \d\d:|$)/, "000-$1"); }
    // The engine's text up to its offset. The name is that of daylight time
    // whenever the offset isn't the present standard offset.
    function zoned(text, date) {
        var minutes = date.getTimezoneOffset(), size = Math.abs(minutes);
        var name = zone(minutes !== west(standard));
        return dated(text.slice(0, -5)) + (minutes > 0 ? "-" : "+")
            + two(Math.floor(size / 60)) + two(size % 60)
            + (name ? " (" + name + ")" : "");
    }
    function shown(name, make) {
        define(Date.prototype, name, function () {
            return isNaN(this.getTime()) ? "Invalid Date" : make(this);
        });
    }
    shown("toString", function (date) { return zoned(text.call(date), date); });
    shown("toLocaleString", function (date) { return zoned(text.call(date), date); });
    shown("toTimeString", function (date) { return zoned(time.call(date), date); });
    shown("toDateString", function (date) { return dated(day.call(date)); });
    shown("toUTCString", function (date) { return dated(universal.call(date)); });
    shown("toGMTString", function (date) { return dated(universal.call(date)); });
    function toISOString() {
        return iso.call(this).replace(/^\+0*/, "").replace(/^-0*/, "000-");
    }
    define(Date.prototype, "toISOString", toISOString);
    shown("toLocaleDateString", function (date) {
        var local = new Date(date.getTime() + offset(date.getTime()));
        return toISOString.call(local).split("T")[0];
    });
    shown("toLocaleTimeString", function (date) {
        return two(date.getHours()) + ":" + two(date.getMinutes()) + ":" + two(date.getSeconds());
    });
})"#;

/// Change the class Date. `name` is the function that the rewritten script
/// calls for the argument of `new Date(value)`.
pub(super) fn install(name: &str, context: &mut Context) -> JsResult<()> {
    let function = context.eval(Source::from_bytes(DATES))?;
    let function = function
        .as_callable()
        .ok_or_else(|| type_error("Missing function for dates"))?;
    let offset = NativeFunction::from_fn_ptr(|_, values, context| {
        let millis = argument(values, 0).to_number(context)?;
        Ok(JsValue::from(
            Iso8601Date::offsetAt(None, millis as i64) as f64
        ))
    });
    let zone = NativeFunction::from_fn_ptr(|_, values, _| {
        let daylight = argument(values, 0).to_boolean();
        Ok(JsString::from(Iso8601Date::defaultTimezoneName(daylight)).into())
    });
    let unknown = NativeFunction::from_fn_ptr(|_, values, context| {
        let text = argument(values, 0).to_string(context)?;
        Err(stop_unavailable(&format!(
            "The format of the date {}",
            text.to_std_string_lossy()
        )))
    });
    let arguments = [
        context.global_object().into(),
        JsString::from(name).into(),
        offset.to_js_function(context.realm()).into(),
        zone.to_js_function(context.realm()).into(),
        unknown.to_js_function(context.realm()).into(),
    ];
    function.call(&JsValue::undefined(), &arguments, context)?;
    Ok(())
}
