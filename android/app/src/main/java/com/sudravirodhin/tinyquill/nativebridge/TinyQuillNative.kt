package com.sudravirodhin.tinyquill.nativebridge

import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json

@Serializable
data class AutoFixDto(
    val heard: String,
    val replacedWith: String,
)

@Serializable
data class SuggestionDto(
    val heard: String,
    val suggested: String,
)

@Serializable
data class SessionFinishDto(
    val text: String,
    val autoFixes: List<AutoFixDto> = emptyList(),
    val suggestions: List<SuggestionDto> = emptyList(),
    val durationMs: Long = 0L,
)

@Serializable
data class DictionaryStatsDto(
    val canonicalCount: Int,
    val hotwordCount: Int,
    val maxHotwords: Int,
    val explicitRuleCount: Int,
    val ignoredCount: Int,
)

@Serializable
data class TeachTakeDto(
    val heardWithHotword: String,
    val heardWithoutHotword: String,
    val usedCarrier: Boolean,
)

@Serializable
data class TeachCandidateDto(
    val heard: String,
    val target: String,
    val seenWithHotword: Int,
    val seenWithoutHotword: Int,
    val riskKind: String,
    val riskReason: String? = null,
    val selectedByDefault: Boolean,
)

@Serializable
data class TeachEvaluateDto(
    val target: String,
    val takesCompleted: Int,
    val hotwordExactMatches: Int,
    val takes: List<TeachTakeDto?> = emptyList(),
    val candidates: List<TeachCandidateDto> = emptyList(),
    val proposedLines: List<String> = emptyList(),
)

@Serializable
data class HistoryEntryDto(
    val timestamp: String,
    val text: String,
    val durationMs: Long,
)

@Serializable
data class ScanSuggestionsDto(
    val autoFixes: List<AutoFixDto> = emptyList(),
    val suggestions: List<SuggestionDto> = emptyList(),
)

object TinyQuillJson {
    val instance: Json = Json {
        ignoreUnknownKeys = true
        isLenient = true
    }
}

object TinyQuillNative {
    init {
        System.loadLibrary("tinyquill_android")
    }

    @JvmStatic
    external fun nativeLoadModels(asrPath: String, vadPath: String, threads: Int): Long

    @JvmStatic
    external fun nativeUnloadModels(engineHandle: Long)

    @JvmStatic
    external fun nativeSessionStart(
        engineHandle: Long,
        dictText: String,
        hotwordScore: Float,
        trailingEllipsis: String,
    ): Long

    @JvmStatic
    external fun nativeSessionPushPcm16(
        sessionHandle: Long,
        pcm16: ShortArray,
        len: Int,
    ): String?

    @JvmStatic
    external fun nativeSessionFinish(sessionHandle: Long): String

    @JvmStatic
    external fun nativeSessionCancel(sessionHandle: Long)

    @JvmStatic
    external fun nativeValidateDictionary(dictText: String): String

    @JvmStatic
    external fun nativeTeachEvaluate(
        engineHandle: Long,
        targetWord: String,
        dictText: String,
        hotwordScore: Float,
        take1Pcm16: ShortArray?,
        take2Pcm16: ShortArray?,
        take3Pcm16: ShortArray?,
    ): String

    @JvmStatic
    external fun nativeHistoryAppend(historyPath: String, text: String, durationMs: Long): String

    @JvmStatic
    external fun nativeHistoryList(historyPath: String, limit: Int): String

    @JvmStatic
    external fun nativeScanSuggestions(historyPath: String, dictText: String): String
}

interface NativeBridge {
    fun loadModels(asrPath: String, vadPath: String, threads: Int): Long
    fun unloadModels(engineHandle: Long)
    fun sessionStart(
        engineHandle: Long,
        dictText: String,
        hotwordScore: Float,
        trailingEllipsis: String,
    ): Long

    fun sessionPushPcm16(sessionHandle: Long, pcm16: ShortArray, len: Int): String?
    fun sessionFinish(sessionHandle: Long): SessionFinishDto
    fun sessionCancel(sessionHandle: Long)
    fun validateDictionary(dictText: String): DictionaryStatsDto
    fun teachEvaluate(
        engineHandle: Long,
        targetWord: String,
        dictText: String,
        hotwordScore: Float,
        take1Pcm16: ShortArray?,
        take2Pcm16: ShortArray?,
        take3Pcm16: ShortArray?,
    ): TeachEvaluateDto
    fun historyAppend(historyPath: String, text: String, durationMs: Long): HistoryEntryDto
    fun historyList(historyPath: String, limit: Int): List<HistoryEntryDto>
    fun scanSuggestions(historyPath: String, dictText: String): ScanSuggestionsDto
}

object DefaultNativeBridge : NativeBridge {
    override fun loadModels(asrPath: String, vadPath: String, threads: Int): Long =
        TinyQuillNative.nativeLoadModels(asrPath, vadPath, threads)

    override fun unloadModels(engineHandle: Long) {
        TinyQuillNative.nativeUnloadModels(engineHandle)
    }

    override fun sessionStart(
        engineHandle: Long,
        dictText: String,
        hotwordScore: Float,
        trailingEllipsis: String,
    ): Long = TinyQuillNative.nativeSessionStart(
        engineHandle,
        dictText,
        hotwordScore,
        trailingEllipsis,
    )

    override fun sessionPushPcm16(sessionHandle: Long, pcm16: ShortArray, len: Int): String? =
        TinyQuillNative.nativeSessionPushPcm16(sessionHandle, pcm16, len)

    override fun sessionFinish(sessionHandle: Long): SessionFinishDto {
        val raw = TinyQuillNative.nativeSessionFinish(sessionHandle)
        return TinyQuillJson.instance.decodeFromString(SessionFinishDto.serializer(), raw)
    }

    override fun sessionCancel(sessionHandle: Long) {
        TinyQuillNative.nativeSessionCancel(sessionHandle)
    }

    override fun validateDictionary(dictText: String): DictionaryStatsDto {
        val raw = TinyQuillNative.nativeValidateDictionary(dictText)
        return TinyQuillJson.instance.decodeFromString(DictionaryStatsDto.serializer(), raw)
    }

    override fun teachEvaluate(
        engineHandle: Long,
        targetWord: String,
        dictText: String,
        hotwordScore: Float,
        take1Pcm16: ShortArray?,
        take2Pcm16: ShortArray?,
        take3Pcm16: ShortArray?,
    ): TeachEvaluateDto {
        val raw = TinyQuillNative.nativeTeachEvaluate(
            engineHandle = engineHandle,
            targetWord = targetWord,
            dictText = dictText,
            hotwordScore = hotwordScore,
            take1Pcm16 = take1Pcm16,
            take2Pcm16 = take2Pcm16,
            take3Pcm16 = take3Pcm16,
        )
        return TinyQuillJson.instance.decodeFromString(TeachEvaluateDto.serializer(), raw)
    }

    override fun historyAppend(historyPath: String, text: String, durationMs: Long): HistoryEntryDto {
        val raw = TinyQuillNative.nativeHistoryAppend(historyPath, text, durationMs)
        return TinyQuillJson.instance.decodeFromString(HistoryEntryDto.serializer(), raw)
    }

    override fun historyList(historyPath: String, limit: Int): List<HistoryEntryDto> {
        val raw = TinyQuillNative.nativeHistoryList(historyPath, limit)
        return TinyQuillJson.instance.decodeFromString(raw)
    }

    override fun scanSuggestions(historyPath: String, dictText: String): ScanSuggestionsDto {
        val raw = TinyQuillNative.nativeScanSuggestions(historyPath, dictText)
        return TinyQuillJson.instance.decodeFromString(ScanSuggestionsDto.serializer(), raw)
    }
}
