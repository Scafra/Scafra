<?php

namespace App\Models;

use Illuminate\Database\Eloquent\Model;

class Loan extends Model
{
    public $timestamps = false;

    protected $fillable = ['book_id', 'reader', 'due'];

    protected $attributes = ['returned' => false];

    protected function casts(): array
    {
        return ['due' => 'immutable_datetime', 'returned' => 'boolean'];
    }
}
