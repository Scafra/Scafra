<?php

use Illuminate\Support\Facades\Schedule;

Schedule::command('library:remind')
    ->dailyAt('07:00')
    ->timezone('Europe/Copenhagen')
    ->onOneServer();
