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

/* Original ownership and range-checking adapter for the MIT timelib API. */
#include <stdint.h>
#include <stddef.h>
#include <stdlib.h>
#include <limits.h>
#include <string.h>
#include "timelib.h"

typedef struct {
    timelib_time *time;
    timelib_error_container *errors;
} mako_parse;

static timelib_tzinfo *no_named_zone(const char *name, const timelib_tzdb *db, int *error) {
    (void)name; (void)db;
    if (error) *error = TIMELIB_ERROR_NO_SUCH_TIMEZONE;
    return NULL;
}

static const timelib_format_specifier parse_formats[] = {
    {'Y', TIMELIB_FORMAT_YEAR_FOUR_DIGIT},
    {'m', TIMELIB_FORMAT_MONTH_TWO_DIGIT},
    {'d', TIMELIB_FORMAT_DAY_TWO_DIGIT},
    {'H', TIMELIB_FORMAT_HOUR_TWO_DIGIT_24_MAX},
    {'M', TIMELIB_FORMAT_MINUTE_TWO_DIGIT},
    {'S', TIMELIB_FORMAT_SECOND_TWO_DIGIT},
    {'L', TIMELIB_FORMAT_MILLISECOND_THREE_DIGIT},
    {'b', TIMELIB_FORMAT_TEXTUAL_MONTH_3_LETTER},
    {'B', TIMELIB_FORMAT_TEXTUAL_MONTH_FULL},
    {'j', TIMELIB_FORMAT_DAY_OF_YEAR},
    {'G', TIMELIB_FORMAT_YEAR_ISO},
    {'V', TIMELIB_FORMAT_WEEK_OF_YEAR_ISO},
    {'u', TIMELIB_FORMAT_DAY_OF_WEEK_ISO},
    {'z', TIMELIB_FORMAT_TIMEZONE_OFFSET},
    {'Z', TIMELIB_FORMAT_TIMEZONE_OFFSET_MINUTES},
    {0, TIMELIB_FORMAT_END}
};

void mako_parse_free(mako_parse *parsed) {
    if (!parsed) return;
    if (parsed->time) timelib_time_dtor(parsed->time);
    if (parsed->errors) timelib_error_container_dtor(parsed->errors);
    free(parsed);
}

mako_parse *mako_parse_create(const char *input, size_t length, const char *format) {
    if (!input || length > INT_MAX) return NULL;
    mako_parse *parsed = calloc(1, sizeof *parsed);
    if (!parsed) return NULL;
    /* The format parser also reads the terminating byte, despite accepting
       an explicit input length. Own that byte at this adapter boundary. */
    char *terminated = malloc(length + 1);
    if (!terminated) { free(parsed); return NULL; }
    memcpy(terminated, input, length);
    terminated[length] = 0;
    if (format) {
        timelib_format_config config = {parse_formats, '%'};
        parsed->time = timelib_parse_from_format_with_map(format, terminated, length,
            &parsed->errors, timelib_builtin_db(), no_named_zone, &config);
    } else {
        parsed->time = timelib_strtotime(terminated, length, &parsed->errors,
            timelib_builtin_db(), no_named_zone);
    }
    free(terminated);
    if (!parsed->time || !parsed->errors) {
        mako_parse_free(parsed);
        return NULL;
    }
    return parsed;
}

int mako_parse_error_count(const mako_parse *parsed, int warnings) {
    if (!parsed || !parsed->errors) return -1;
    return warnings ? parsed->errors->warning_count : parsed->errors->error_count;
}

const char *mako_parse_error(const mako_parse *parsed, int warnings, int index,
                           int *code, int *position, uint8_t *character) {
    int count = mako_parse_error_count(parsed, warnings);
    if (index < 0 || index >= count || !code || !position || !character) return NULL;
    const timelib_error_message *messages = warnings ? parsed->errors->warning_messages
                                                    : parsed->errors->error_messages;
    const timelib_error_message *entry = &messages[index];
    *code = entry->error_code;
    *position = entry->position;
    *character = (uint8_t)entry->character;
    return entry->message;
}

const char *mako_parse_abbreviation(const mako_parse *parsed) {
    return parsed && parsed->time ? parsed->time->tz_abbr : NULL;
}

int64_t mako_parse_microseconds(const mako_parse *parsed) {
    return parsed && parsed->time ? parsed->time->us : 0;
}

/* Status: 0 success, 1 invalid zone, 2 allocation, 3 duration overflow,
   4 invalid input, 5 parse diagnostics, 6 incomplete, 7 offset conflict,
   8 abbreviation conflict, 9 other timezone conflict, 10 microsecond addition overflow. */
int mako_parse_finish(mako_parse *parsed, const char *zone, int32_t offset, int64_t *result) {
    if (!parsed || !parsed->time || !result) return 4;
    if (mako_parse_error_count(parsed, 0) || mako_parse_error_count(parsed, 1)) return 5;
    timelib_time *t = parsed->time;
    if (t->h == TIMELIB_UNSET && t->i == TIMELIB_UNSET && t->s == TIMELIB_UNSET) {
        t->h = 0; t->i = 0; t->s = 0; t->us = 0;
    }
    if (t->y == TIMELIB_UNSET || t->m == TIMELIB_UNSET || t->d == TIMELIB_UNSET ||
        t->h == TIMELIB_UNSET || t->i == TIMELIB_UNSET || t->s == TIMELIB_UNSET) return 6;
    int non_utc = (zone && zone[0]) || offset != 0;
    if (non_utc && t->zone_type != 0) {
        if (t->zone_type == 1) return 7;
        if (t->zone_type == 2) return 8;
        return 9;
    }
    timelib_tzinfo *info = NULL;
    if (zone && zone[0]) {
        int error = 0;
        info = timelib_parse_tzfile(zone, timelib_builtin_db(), &error);
        if (!info) return 1;
        timelib_set_timezone(t, info);
    } else if (offset != 0) timelib_set_timezone_from_offset(t, offset);
    timelib_update_ts(t, NULL);
    timelib_update_from_sse(t);
    __int128 micros = (__int128)t->sse * 1000000;
    int status = 0;
    if (micros < INT64_MIN || micros > INT64_MAX) status = 3;
    else {
        uint64_t bits = (uint64_t)(int64_t)micros + (uint64_t)t->us;
        int64_t total;
        memcpy(&total, &bits, sizeof total);
        __int128 exact = micros + t->us;
        if (exact < INT64_MIN || exact > INT64_MAX) {
            *result = total;
            status = 10;
        } else *result = total / 1000;
    }
    /* The timezone owner outlives update_from_sse; no later time operation is allowed. */
    t->tz_info = NULL;
    if (info) timelib_tzinfo_dtor(info);
    return status;
}

/* Original adapter for the offset used by date-string formatting. */
int mako_calendar_offset(int64_t milliseconds, const char *zone,
                         int32_t fixed_offset, int32_t *output) {
    if (!output) return 4;
    if (!zone) {
        *output = fixed_offset;
        return 0;
    }
    int error = 0;
    timelib_tzinfo *info = timelib_parse_tzfile(zone, timelib_builtin_db(), &error);
    if (!info) return 1;
    /* Offset lookup truncates negative milliseconds toward zero. Calendar
       fields use floor division instead; preserve that observed distinction. */
    int found = timelib_get_time_zone_offset_info(milliseconds / 1000, info,
                                                   output, NULL, NULL);
    timelib_tzinfo_dtor(info);
    return found ? 0 : 3;
}

/* Original adapter for relative timelib intervals. Unit validation, calendar
   month adjustment and overflow decisions belong to the Rust caller. */
int mako_calendar_add_interval(int64_t milliseconds, const char *zone,
                              int32_t offset, const int64_t interval[6],
                              int64_t result[2]) {
    if (!interval || !result) return 4;
    timelib_time *start = timelib_time_ctor();
    timelib_rel_time *relative = timelib_rel_time_ctor();
    timelib_tzinfo *info = NULL;
    if (!start || !relative) {
        if (start) timelib_time_dtor(start);
        if (relative) timelib_rel_time_dtor(relative);
        return 2;
    }
    timelib_sll seconds = milliseconds / 1000;
    if (milliseconds % 1000 < 0) --seconds;
    /* Sub-day intervals in a named zone operate on UTC elapsed time. Larger
       intervals retain the local civil clock across offset transitions. */
    if (zone && (interval[0] || interval[1] || interval[2])) {
        int error = 0;
        info = timelib_parse_tzfile(zone, timelib_builtin_db(), &error);
        if (!info) {
            timelib_time_dtor(start); timelib_rel_time_dtor(relative); return 1;
        }
        timelib_set_timezone(start, info);
        timelib_unixtime2local(start, seconds);
    } else if (!zone && offset != 0) {
        timelib_set_timezone_from_offset(start, offset);
        timelib_unixtime2local(start, seconds);
    } else {
        timelib_unixtime2gmt(start, seconds);
    }
    /* Preserve the observed signed fractional remainder, independently of
       the floor division used when constructing the calendar fields. */
    start->us = (milliseconds % 1000) * 1000;
    relative->y = interval[0]; relative->m = interval[1]; relative->d = interval[2];
    relative->h = interval[3]; relative->i = interval[4]; relative->s = interval[5];
    timelib_time *end = timelib_add(start, relative);
    int status = end ? 0 : 2;
    if (end) { result[0] = end->sse; result[1] = end->us; }
    if (end) timelib_time_dtor(end);
    timelib_time_dtor(start); timelib_rel_time_dtor(relative);
    if (info) timelib_tzinfo_dtor(info);
    return status;
}
