#include <stdint.h>
#include <limits.h>
#include <string.h>
#include "timelib.h"

_Static_assert(sizeof(timelib_sll) == sizeof(int64_t), "timelib time width");

int mako_calendar_zone_valid(const char *name) {
    if (!name) return 0;
    int count = 0;
    const timelib_tzdb_index_entry *entries =
        timelib_timezone_identifiers_list(timelib_builtin_db(), &count);
    for (int index = 0; index < count; index++) {
        if (strcmp(name, entries[index].id) == 0) return 1;
    }
    return 0;
}

int mako_calendar_parts(int64_t millis, const char *zone, int32_t offset,
                        int64_t result[13]) {
    timelib_time *time = timelib_time_ctor();
    timelib_tzinfo *info = 0;
    if (!time) return 2;
    timelib_sll seconds = millis / 1000;
    int64_t remainder = millis % 1000;
    if (remainder < 0) {
        remainder += 1000;
        seconds--;
    }
    if (zone) {
        int error = 0;
        info = timelib_parse_tzfile(zone, timelib_builtin_db(), &error);
        if (!info) {
            timelib_time_dtor(time);
            return 1;
        }
        timelib_set_timezone(time, info);
        timelib_unixtime2local(time, seconds);
    } else if (offset != 0) {
        timelib_set_timezone_from_offset(time, offset);
        timelib_unixtime2local(time, seconds);
    } else {
        timelib_unixtime2gmt(time, seconds);
    }
    timelib_sll iso_year, iso_week, iso_day;
    timelib_isodate_from_date(time->y, time->m, time->d,
                             &iso_year, &iso_week, &iso_day);
    int weekday = timelib_day_of_week(time->y, time->m, time->d);
    int yearday = timelib_day_of_year(time->y, time->m, time->d);
    result[0] = time->y;
    result[1] = time->m;
    result[2] = time->d;
    result[3] = weekday + 1;
    result[4] = yearday + 1;
    result[5] = time->h;
    result[6] = time->i;
    result[7] = time->s;
    result[8] = remainder;
    result[9] = (yearday + 7 - weekday) / 7;
    result[10] = iso_day;
    result[11] = iso_week;
    result[12] = iso_year;
    timelib_time_dtor(time);
    if (info) timelib_tzinfo_dtor(info);
    return 0;
}

/* Original inverse-calendar bridge with explicit bounded inputs. */
int mako_calendar_from_parts(const int64_t p[7], int iso, const char *zone,
                         int32_t offset, int64_t *result) {
    if (!p || !result || (iso != 0 && iso != 1) || p[0] < 1 || p[0] > 9999) return 4;
    for (int n = 1; n <= 4; ++n) {
        if (p[n] < INT16_MIN || p[n] > INT16_MAX) return 4;
    }
    if (p[5] < -(INT64_MAX / 1000) * 2 || p[5] > (INT64_MAX / 1000) * 2 ||
        p[6] < INT64_MIN / 1000 || p[6] > INT64_MAX / 1000) return 3;
    timelib_time *t = timelib_time_ctor();
    timelib_tzinfo *info = 0;
    if (!t) return 2;
    if (iso) timelib_date_from_isodate(p[0], p[1], p[2], &t->y, &t->m, &t->d);
    else { t->y = p[0]; t->m = p[1]; t->d = p[2]; }
    t->h = p[3]; t->i = p[4]; t->s = p[5]; t->us = p[6] * 1000;
    if (zone && zone[0]) {
        int error = 0;
        info = timelib_parse_tzfile(zone, timelib_builtin_db(), &error);
        if (!info) { timelib_time_dtor(t); return 1; }
        timelib_set_timezone(t, info);
    } else timelib_set_timezone_from_offset(t, offset);
    timelib_update_ts(t, info);
    __int128 whole = (__int128)t->sse * 1000;
    int64_t fraction = t->us / 1000;
    timelib_time_dtor(t);
    if (info) timelib_tzinfo_dtor(info);
    if (whole < INT64_MIN || whole > INT64_MAX) return 3;
    /* Captured behavior checks the seconds conversion before adding the
       normalized fraction. Unsigned addition makes the observed wrap defined. */
    uint64_t bits = (uint64_t)(int64_t)whole + (uint64_t)fraction;
    memcpy(result, &bits, sizeof bits);
    return 0;
}
